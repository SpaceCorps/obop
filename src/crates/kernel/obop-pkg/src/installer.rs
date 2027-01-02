//! Installing, upgrading and removing packages at runtime, and the admin commands that expose
//! it through the same dispatcher as everything else (REST, MCP and CLI, with agents limited
//! to proposing).
//!
//! An install is a plan (D55): the module asked for, plus the dependencies it needs from the
//! marketplace, in dependency order, each checked against the running core and against the
//! installed modules that depend on it. The plan is applied as one operation: if a step fails,
//! the steps already applied are undone.

use crate::manifest::{Manifest, Requirement};
use crate::marketplace::{Bundled, Listing, Marketplace};
use crate::migrate;
use crate::resolve::{self, Plan, StepAction, World};
use crate::semver::Version;
use crate::views::{self, Ctx};
use obop_commands::{ADMIN_GROUP, ANY_GROUP, Dispatcher, Store, Value};
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module, ModuleMeta, intern};
use obop_storage::{ApplyError, Backend, Fields, Op};
use obop_types::DataClass;
use serde_json::Value as J;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

const TABLE: &str = "obop_package";

/// A check that runs before an update or rollback that rewrites stored records (OBR-DAT-053,
/// D73): the binary plugs in the automatic verified backup, so the data steps of a module
/// upgrade never run without a way back. It runs with the module lock held and before any write;
/// an `Err` stops the operation with nothing changed.
/// Whether a model holds records, for deciding that a data step rewrites something: a count that
/// could not be read is taken to mean it does (the gate fails closed, never open).
/// `(module, from, to, steps)`: the data steps a plan runs for one package.
type DataSteps = (String, String, String, Vec<migrate::Step>);

pub(crate) fn holds_records(count: Result<usize, String>) -> bool {
    count.map_or(true, |n| n > 0)
}

pub trait MigrationGate: Send + Sync {
    fn before(&self, what: &GateRequest) -> Result<GateReceipt, String>;
}

/// What is about to run.
#[derive(Debug, Clone)]
pub struct GateRequest {
    /// `module.upgrade` or `module.rollback`.
    pub command: &'static str,
    /// The packages whose data steps run, with their versions: `crm 0.1.0->0.2.0`.
    pub modules: Vec<String>,
    /// The steps in words, as in the audit record.
    pub steps: Vec<String>,
    pub by: String,
}

/// What the gate did, to be written into the ledger rows of the operation.
#[derive(Debug, Clone, Default)]
pub struct GateReceipt {
    /// The verified backup taken first (its file name), if the gate took or found one.
    pub backup_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PackageInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// `builtin`, `upload` or `marketplace`.
    pub source: String,
    pub models: Vec<String>,
    pub groups: Vec<String>,
    /// Catalogue metadata (D55); for a built-in module declared in code.
    pub meta: ModuleMeta,
    /// Unix seconds; none for a built-in module.
    pub installed_at: Option<u64>,
    pub installed_by: Option<String>,
    /// The registry view of the module, for the contents summary.
    pub module: Module,
    /// Release notes of the installed version.
    pub changelog: String,
    /// The version an update replaced, kept so the update can be undone.
    pub rollback: Option<RollbackInfo>,
    /// Unix seconds of the last update, if there was one. The stored package record keeps it under
    /// the key `updated_at` (it is not a model's record, so the name is free there); the module
    /// list shows it as `upgraded_at`, because `updated_at` is a system field of every record (D75).
    pub upgraded_at: Option<u64>,
}

/// What a package remembers of the version before its last update (D63).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackInfo {
    pub version: String,
    /// Data steps of the update that cannot be undone (a dropped field). Not empty: the update
    /// can only be reverted from a backup.
    pub irreversible: Vec<String>,
}

/// What an install did, step by step.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The module that was asked for.
    pub root: PackageInfo,
    /// Every module the plan installed or upgraded, dependencies first.
    pub applied: Vec<(PackageInfo, StepAction)>,
    pub warnings: Vec<String>,
}

pub struct Installer {
    pub(crate) backend: Arc<dyn Backend>,
    store: Store,
    dispatcher: Weak<Dispatcher>,
    builtin: Vec<Module>,
    /// The model names no package may declare: the models of the built-in modules given to
    /// [`Installer::new`], every model the dispatcher already had when the installer was made (the
    /// ones that were registered before any package), the names the registry reserves for the
    /// platform ([`obop_registry::RESERVED_MODELS`], `device` among them) and the tables the
    /// program's own crates read and write by name ([`obop_registry::INTERNAL_TABLES`]: the
    /// accounts, the sessions, the package records ... which are not models of any module, so the
    /// dispatcher does not know them). The install plan, the upgrade plan and `register`, which
    /// every route registers a package through (install, upgrade, rollback, undo, the sync with
    /// another process and the load at start), all ask this one set. (A model that a module
    /// registers later is not in it; `register` asks the dispatcher who owns a model, too.)
    reserved: BTreeSet<String>,
    /// The module ids no package may take: the ids of the built-in modules given to
    /// [`Installer::new`] and of every module the dispatcher already had **with a command** when the
    /// installer was made (the binary registers some, such as the one for the SIE exchange, that it
    /// does not hand to the installer as built-in; a module that has only an observer or a guard is
    /// not in the dispatcher's list of modules, so it is not here: docs/ISSUES.md K58). A package
    /// with one of these ids would be registered under the module's id, and removed together with
    /// the module's commands by the next uninstall, upgrade or sync. (A module that something else
    /// registers later is caught by `id_conflict`, which asks the dispatcher too.)
    reserved_ids: BTreeSet<String>,
    /// The ids of the modules that are compiled in and switched off (D98 C3), given to
    /// [`Installer::new_reserving`]. An installed package that needs one is not loaded at start.
    kept_ids: BTreeSet<String>,
    /// The ids of the modules this installer has registered, and only those. The installer removes
    /// only what it registered, and lets a package register again the models of a module of its own
    /// id only if the installer made that module: a module of the same id that anything else
    /// registered is not the package's. The set is not reconciled with the dispatcher: a module of
    /// the installer's that something else unregisters, and whose id a program module then takes, is
    /// still believed to be ours (nothing but the installer unregisters a module in the binary
    /// today, so that cannot happen there).
    ours: Mutex<BTreeSet<String>>,
    /// Why this process did not register a stored package, by package id: the reason of its last
    /// attempt (the load at start, the sync with another process, the restore after a failed
    /// upgrade or a rollback). Only read for a package that is not in `ours`
    /// ([`Installer::not_loaded`]), so an entry that a later success made old is never shown.
    failures: Mutex<BTreeMap<String, String>>,
    /// The ids of the stored packages this process did not register because they need a module
    /// that is switched off, or a package that does (D98 C3), so that a sync can load them when
    /// that stops being true. A package that failed for another reason is never here.
    held_off: Mutex<BTreeSet<String>>,
    market: Arc<dyn Marketplace>,
    /// Plans are applied one at a time.
    pub(crate) apply: Mutex<()>,
    /// What this process has registered, by package id (a fingerprint of the stored record), so
    /// a change made through another process can be told from this process's own (sync.rs).
    pub(crate) registered: Mutex<std::collections::BTreeMap<String, String>>,
    pub(crate) seen_version: std::sync::atomic::AtomicU64,
    /// When this process last looked at the shared counter, on [`Installer::clock_ms`].
    pub(crate) last_check_ms: std::sync::atomic::AtomicU64,
    /// When this installer was made: the start of [`Installer::clock_ms`].
    pub(crate) made: std::time::Instant,
    /// The backup gate of updates that rewrite records (see [`MigrationGate`]).
    gate: Mutex<Option<Arc<dyn MigrationGate>>>,
}

/// An installed package that this process has not loaded ([`Installer::not_loaded`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotLoaded {
    pub id: String,
    /// The name its manifest gives it; the id when the stored manifest cannot be read.
    pub name: String,
    pub version: String,
    /// Why, in the words the process wrote to its log.
    pub reason: String,
}

/// The reason of a package that is not loaded and for which this process noted none.
const NO_REASON: &str =
    "this process has not loaded it and noted no reason; restart it and read the start log";

/// What it takes to put a step back in this process's registry. Nothing is written to the
/// database before the whole plan commits, so there is nothing to undo there.
struct Undo {
    id: String,
    previous: Option<Fields>,
}

/// The locks held while the installed set changes.
struct Exclusive<'a> {
    _process: std::sync::MutexGuard<'a, ()>,
    _database: obop_storage::LockGuard,
}

/// Why a plan was not applied: `Retry` when a record changed under the batch (nothing was
/// written, the plan can be made again), `Refused` for anything final.
enum Failure {
    Retry(String),
    Refused(String),
}

/// Whether one installed package runs on a given core version.
#[derive(Debug, Clone)]
pub struct CoreCompat {
    pub id: String,
    pub name: String,
    pub version: String,
    pub requires_core: String,
    pub compatible: bool,
    pub reasons: Vec<String>,
}

/// An installed package with a newer version on offer.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub id: String,
    pub installed: String,
    pub available: String,
    /// Whether the update can be applied here now.
    pub ok: bool,
    pub blockers: Vec<String>,
    pub changelog: String,
}

/// What `update_all` did.
#[derive(Debug, Clone)]
pub struct UpdateAll {
    pub applied: Vec<(PackageInfo, StepAction)>,
    /// Packages with an update that was not applied, with why.
    pub skipped: Vec<(String, String)>,
}

/// The cross-process lock that serialises changes to the installed set.
const LOCK: &str = "modules.apply";

/// Where a plan starts.
pub enum Request<'a> {
    /// The text of an `obop.toml` (an upload).
    Manifest(&'a str),
    /// A package of the marketplace by id.
    Market(&'a str),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs())
}

/// A model name that came from a stored record, as the message of a refusal may show it: ASCII
/// letters, digits and `_` only (no line break, quote or look-alike letter), at most 40 of them.
fn shown_name(model: &str) -> String {
    model
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(40)
        .collect()
}

/// What a refusal to register a package says to do. The first remedy is the one that works whatever
/// the table holds: an update cannot remove a model that has records (they would be orphaned), and
/// the table of a built-in model always has some.
const REGISTER_REMEDY: &str = "Uninstall the package; its records stay where they are. A new version that renames the model is accepted only while the model holds no records. To take the records along: docs/DEPLOY.md, \"When a new version takes a name of yours\"";

/// Why a package is not registered: it declares a model named like a built-in one, or a table of the
/// program. `device` keeps its own text (the devices of mobile apps, the D64 amendment). Both name
/// the model and the remedy, and say that nothing of the package is touched.
fn reserved_model_refusal(model: &str) -> String {
    if model == obop_commands::devices::MODEL {
        return "it declares a model named `device`, which this version of obop keeps for the devices of mobile apps (a built-in model of Customize), so it is not registered. Its records are untouched. Rename the model in a new version of the package, or export its records and uninstall it"
            .to_string();
    }
    format!(
        "it declares a model named `{model}`, which this version of obop keeps for its own records (a built-in model or a table of the program), so it is not registered. Its records are untouched. {REGISTER_REMEDY}"
    )
}

/// Why a package is not registered: it declares a model named like the prefix of a module's route
/// tree (D102 R1), so `/api/{model}/{command}` would never be reached for it.
fn route_prefix_refusal(model: &str) -> String {
    format!(
        "it declares a model named `{model}`, which is the prefix a module serves its routes under (`/api/{model}/...`), so it is not registered. Its records are untouched. {REGISTER_REMEDY}"
    )
}

/// Why a package is not registered: it declares a model that another module has registered.
fn owned_model_refusal(model: &str, owner: &str) -> String {
    format!(
        "it declares a model named `{model}`, which the module `{owner}` already has, so it is not registered. Its records are untouched. {REGISTER_REMEDY}"
    )
}

/// What a package whose id the program has taken is told to do. Its models are named after its id,
/// so nothing but another id helps, and only a version that still loads the package can read its
/// records to copy them.
const ID_REMEDY: &str = "To keep using it, go back to the version of obop that still loads it, install it there under another id, copy its records over, delete the old ones and uninstall this one; then update again (docs/DEPLOY.md, \"When a new version takes a name of yours\")";

/// Why a package is not registered: its id is the id of a module the program has (a built-in module,
/// or one that the binary registers itself). A new version of obop can bring one, as 0.2.4 brought
/// `ai` and `files`.
fn builtin_id_refusal(id: &str) -> String {
    format!(
        "its id `{id}` is the id of a built-in module of this version of obop, so it is not registered. Its record and its records are untouched; nothing of the built-in module was changed. {ID_REMEDY}"
    )
}

/// Why a package is not registered: a package it needs is installed and is not loaded.
fn needs_not_loaded(dep: &str, why: &str) -> String {
    format!("it needs the package {dep}, which is not loaded: {why}")
}

/// Why a package may not take a module id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdConflict {
    /// A built-in module, or one that the binary registered before the installer was made.
    Program,
    /// A module that something other than this installer registered since.
    Registered,
}

/// Why a package is not registered: a module with its id is registered, and the installer did not
/// register it.
fn registered_id_refusal(id: &str) -> String {
    format!(
        "its id `{id}` is the id of a module that is registered and is not a package, so it is not registered. Its record and its records are untouched; nothing of that module was changed. {ID_REMEDY}"
    )
}

/// Why a package is not registered: the record is kept under another id than the one its manifest
/// declares. Both are shown the way a stored name is shown.
fn key_mismatch_refusal(key: &str, id: &str) -> String {
    format!(
        "the record is kept under the id `{}`, but its manifest declares the id `{}`, so it is not registered. Its record is untouched",
        shown_name(key),
        shown_name(id)
    )
}

impl Installer {
    pub fn new(
        store: Store,
        dispatcher: &Arc<Dispatcher>,
        builtin: Vec<Module>,
        market: Arc<dyn Marketplace>,
    ) -> Arc<Self> {
        Self::new_reserving(store, dispatcher, builtin, market, &[])
    }

    /// As [`Installer::new`], and no package may take the id or a model name of a module in
    /// `kept` either: modules that are compiled in and switched off (D98 C3). They are not built
    /// in, so a package cannot depend on them and the listings do not show them, but their data
    /// stays in the store and a package must not write under their names while they are off.
    pub fn new_reserving(
        store: Store,
        dispatcher: &Arc<Dispatcher>,
        builtin: Vec<Module>,
        market: Arc<dyn Marketplace>,
        kept: &[Module],
    ) -> Arc<Self> {
        // Taken now, before the installer registers anything: what the dispatcher holds at this
        // moment was put there by the program, never by a package. (The models of the built-in
        // modules that are bound later, such as the accounts and the devices, are in `builtin`.)
        // The tables of the program that no module registers are named by the registry, not
        // learned here: the dispatcher cannot tell us about a table it never saw.
        let reserved = builtin
            .iter()
            .flat_map(|m| m.models.iter().map(|x| x.name.to_string()))
            .chain(dispatcher.model_names())
            .chain(
                kept.iter()
                    .flat_map(|m| m.models.iter().map(|x| x.name.to_string())),
            )
            .chain(obop_registry::RESERVED_MODELS.map(String::from))
            .chain(obop_registry::INTERNAL_TABLES.map(String::from))
            .collect();
        let reserved_ids = builtin
            .iter()
            .chain(kept)
            .map(|m| m.id.clone())
            .chain(dispatcher.module_ids())
            .collect();
        let kept_ids = kept.iter().map(|m| m.id.clone()).collect();
        Arc::new(Self {
            backend: store.backend(),
            store,
            dispatcher: Arc::downgrade(dispatcher),
            builtin,
            reserved,
            reserved_ids,
            kept_ids,
            ours: Mutex::default(),
            failures: Mutex::default(),
            held_off: Mutex::default(),
            market,
            apply: Mutex::new(()),
            registered: Mutex::default(),
            seen_version: Default::default(),
            last_check_ms: Default::default(),
            made: std::time::Instant::now(),
            gate: Mutex::new(None),
        })
    }

    /// Whether no package may declare a model of this name: the set taken at start, and the names
    /// a route tree serves at `/api/<name>/` (D102 R1), which the dispatcher learns later.
    fn is_reserved(&self, name: &str) -> bool {
        self.reserved.contains(name)
            || self
                .dispatcher
                .upgrade()
                .is_some_and(|d| d.model_name_reserved(name))
    }

    /// Install the gate that runs before an update with data steps.
    pub fn set_gate(&self, gate: Arc<dyn MigrationGate>) {
        *self.gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }

    /// The data steps a plan would run, per package: `(module, from, to, steps)`.
    ///
    /// A refused count is an error, not "no records": a step that rewrites stored records must
    /// not lose its backup because the store was busy when they were counted.
    fn data_steps_of(&self, plan: &Plan) -> Result<Vec<DataSteps>, String> {
        let mut out = Vec::new();
        let refused = std::cell::RefCell::new(None::<String>);
        for step in plan.work() {
            if step.action != StepAction::Upgrade {
                continue;
            }
            let Ok(Some(old)) = self.backend.get(TABLE, &step.id) else {
                continue;
            };
            let Some(om) = old
                .get("manifest")
                .and_then(J::as_str)
                .and_then(|t| Manifest::parse_installed(t).ok())
            else {
                continue;
            };
            let count = |m: &str| match self.backend.count(m) {
                Ok(n) => n,
                Err(e) => {
                    refused.borrow_mut().get_or_insert(e);
                    0
                }
            };
            // A step on a model that holds no records rewrites nothing: it needs no backup.
            let steps: Vec<migrate::Step> = migrate::plan_data(&om, &step.manifest, &count)
                .steps
                .into_iter()
                .filter(|s| holds_records(self.backend.count(&s.model)))
                .collect();
            if !steps.is_empty() {
                out.push((
                    step.id.clone(),
                    om.module.version.clone(),
                    step.manifest.module.version.clone(),
                    steps,
                ));
            }
        }
        if let Some(e) = refused.into_inner() {
            return Err(format!("the records of a module could not be counted: {e}"));
        }
        Ok(out)
    }

    /// Run the gate for `command` over `steps` (the data steps about to run); `None` when there
    /// is nothing to guard or no gate is installed.
    fn run_gate(
        &self,
        command: &'static str,
        modules: Vec<String>,
        steps: Vec<String>,
        by: &str,
    ) -> Result<Option<GateReceipt>, String> {
        if steps.is_empty() {
            return Ok(None);
        }
        let gate = self.gate.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(gate) = gate else {
            return Ok(None);
        };
        gate.before(&GateRequest {
            command,
            modules,
            steps,
            by: by.to_string(),
        })
        .map(Some)
        .map_err(|e| format!("not changed: {e}"))
    }

    pub(crate) fn d(&self) -> Result<Arc<Dispatcher>, String> {
        self.dispatcher
            .upgrade()
            .ok_or_else(|| "server is shutting down".into())
    }

    /// The running core version.
    pub fn core_version(&self) -> Version {
        Version::parse(obop_types::CORE_VERSION).unwrap_or_else(|_| Version::new(0, 0, 0))
    }

    fn info(m: &Manifest, source: &str, at: Option<u64>, by: Option<String>) -> PackageInfo {
        // A summary of a package that may be installed already: a name that is reserved now
        // must not empty the contents list of a module that was fine when it was installed.
        let module = m.to_module_installed().unwrap_or_default();
        PackageInfo {
            id: m.module.id.clone(),
            name: m.module.name.clone(),
            version: m.module.version.clone(),
            description: m.module.description.clone(),
            source: source.into(),
            models: m.model.iter().map(|x| x.name.clone()).collect(),
            groups: m.groups(),
            meta: m.module_meta(),
            installed_at: at,
            installed_by: by,
            module,
            changelog: m.module.changelog.clone(),
            rollback: None,
            upgraded_at: None,
        }
    }

    /// As `info`, with what the stored record adds: the last update and the way back.
    fn info_stored(m: &Manifest, f: &Fields) -> PackageInfo {
        let mut p = Self::info(
            m,
            f.get("source").and_then(J::as_str).unwrap_or("upload"),
            f.get("installed_at").and_then(J::as_u64),
            f.get("installed_by").and_then(J::as_str).map(String::from),
        );
        p.upgraded_at = f.get("updated_at").and_then(J::as_u64);
        p.rollback = f
            .get("previous_version")
            .and_then(J::as_str)
            .filter(|_| f.get("previous_manifest").is_some())
            .map(|v| RollbackInfo {
                version: v.to_string(),
                irreversible: f
                    .get("irreversible")
                    .and_then(J::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        p
    }

    fn builtin_info(m: &Module) -> PackageInfo {
        let mut meta = m.meta.clone();
        if meta.version.is_empty() {
            meta.version = obop_types::CORE_VERSION.to_string();
        }
        PackageInfo {
            id: m.id.clone(),
            name: m.name.clone(),
            version: meta.version.clone(),
            description: if m.description.is_empty() {
                meta.summary.clone()
            } else {
                m.description.clone()
            },
            source: "builtin".into(),
            models: m.models.iter().map(|x| x.name.to_string()).collect(),
            groups: m
                .permission_groups()
                .into_iter()
                .map(String::from)
                .collect(),
            meta,
            installed_at: None,
            installed_by: None,
            module: m.clone(),
            changelog: String::new(),
            rollback: None,
            upgraded_at: None,
        }
    }

    pub(crate) fn stored(&self) -> Vec<(String, Fields)> {
        self.backend.list(TABLE).unwrap_or_default()
    }

    /// The manifest of a stored record that is the package it is kept as: it parses, and its id is
    /// the record's key. A record whose two differ is not registered (`stored_manifest` refuses
    /// it), so it is not an installed package: not listed, not counted by the resolver, and its
    /// dependencies hold nothing back. (It can still be uninstalled by its key.)
    fn installed_manifest(key: &str, stored: &Fields) -> Option<Manifest> {
        stored
            .get("manifest")
            .and_then(J::as_str)
            .and_then(|t| Manifest::parse_installed(t).ok())
            .filter(|m| m.module.id == key)
    }

    pub fn list(&self) -> Vec<PackageInfo> {
        let mut v: Vec<_> = self.builtin.iter().map(Self::builtin_info).collect();
        for (key, f) in self.stored() {
            if let Some(m) = Self::installed_manifest(&key, &f) {
                v.push(Self::info_stored(&m, &f));
            }
        }
        v
    }

    /// The manifests of the installed packages, by id.
    pub fn installed_manifests(&self) -> BTreeMap<String, Manifest> {
        self.stored()
            .into_iter()
            .filter_map(|(id, f)| Self::installed_manifest(&id, &f).map(|m| (id, m)))
            .collect()
    }

    /// A package installed from the marketplace before it carried translations has none stored.
    /// When the bundled catalog offers the same version with labels, they are added in memory (the
    /// stored text is left alone); a mismatch that fails validation keeps the stored manifest.
    fn with_bundled_labels(text: &str, source: &str) -> Result<Manifest, String> {
        // The text is that of an installed package (every caller reads it from the store).
        let m = Manifest::parse_installed(text)?;
        if source == "marketplace" && m.labels.is_empty() {
            let labels = crate::marketplace::Bundled::labels_text(&m.module.id);
            let bundled_same = Bundled
                .fetch(&m.module.id)
                .ok()
                .and_then(|t| Manifest::parse(&t).ok())
                .is_some_and(|b| b.module.version == m.module.version);
            if bundled_same
                && !labels.is_empty()
                && let Ok(with) = Manifest::parse_installed(&Manifest::combine(text, &labels))
            {
                return Ok(with);
            }
        }
        Ok(m)
    }

    /// Whether `id` is the id of a module the program had before any package: a built-in module,
    /// or one the binary registers itself and does not give the installer.
    pub(crate) fn reserves_id(&self, id: &str) -> bool {
        self.reserved_ids.contains(id)
    }

    /// Whether this installer made the module `id`.
    fn is_ours(&self, id: &str) -> bool {
        self.ours
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    /// The ids of the packages this installer has registered in this process's dispatcher, sorted.
    /// Never a built-in module or one the binary registers itself.
    pub fn package_ids(&self) -> Vec<String> {
        self.ours
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Why a package may not take the id, if it may not: a module of the program has it, or some
    /// module that this installer did not make has been registered under it since (the dispatcher
    /// knows). `d` is `None` when the dispatcher is gone: only the ids known at the start count.
    fn id_conflict(&self, d: Option<&Dispatcher>, id: &str) -> Option<IdConflict> {
        if self.reserves_id(id) {
            return Some(IdConflict::Program);
        }
        let registered = d.is_some_and(|d| d.module_ids().iter().any(|m| m == id));
        (registered && !self.is_ours(id)).then_some(IdConflict::Registered)
    }

    /// Remove the commands of a package this installer registered. It does nothing for an id the
    /// installer did not register: a record that carries the id of another module, however it got
    /// there, can then not take that module's commands with it.
    pub(crate) fn unregister(&self, d: &Dispatcher, id: &str) {
        self.held_off
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        let removed = self
            .ours
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        if removed {
            d.unregister_module(id);
        }
    }

    /// The manifest of a stored record, with the bundled labels, held to the record's key: the
    /// package is known by its key (the installed set, the sync, the uninstall) and registered
    /// under the id its manifest declares, so a record whose two differ would be registered as one
    /// thing and removed as another, or replace the models of the package that does have that id.
    fn stored_manifest(key: &str, stored: &Fields) -> Result<Manifest, String> {
        let source = stored.get("source").and_then(J::as_str).unwrap_or("upload");
        let m = stored
            .get("manifest")
            .and_then(J::as_str)
            .ok_or_else(|| "no manifest".to_string())
            .and_then(|t| Self::with_bundled_labels(t, source))?;
        if m.module.id != key {
            return Err(key_mismatch_refusal(key, &m.module.id));
        }
        Ok(m)
    }

    /// Why a package may not be registered because of a module that is compiled in and switched
    /// off (D98 C3): it needs one, or it needs an installed package that does (and that package
    /// is not loaded either). `None` for every package of a build that has no such module: the
    /// store is not read then.
    fn needs_switched_off(&self, m: &Manifest) -> Option<String> {
        if self.kept_ids.is_empty() {
            return None;
        }
        let stored: BTreeMap<String, Manifest> = self
            .stored()
            .into_iter()
            .filter_map(|(k, f)| Self::installed_manifest(&k, &f).map(|m| (k, m)))
            .collect();
        let mut seen = BTreeSet::new();
        self.switched_off_in(m, &stored, &mut seen)
    }

    fn switched_off_in(
        &self,
        m: &Manifest,
        stored: &BTreeMap<String, Manifest>,
        seen: &mut BTreeSet<String>,
    ) -> Option<String> {
        if !seen.insert(m.module.id.clone()) {
            return None;
        }
        let deps = m.dependency_ids();
        if let Some(dep) = deps.iter().find(|d| self.kept_ids.contains(*d)) {
            return Some(format!(
                "it needs the module {dep}, which is compiled in and switched off; name {dep} in the instance's list of optional modules"
            ));
        }
        deps.iter().find_map(|dep| {
            let other = stored.get(dep)?;
            self.switched_off_in(other, stored, seen)
                .map(|why| needs_not_loaded(dep, &why))
        })
    }

    /// Whether `m`, which names the id `r.id` as a dependency, means the stored package `other` of
    /// that id and not the module of the program that has the id now: the program's module does not
    /// meet the requirement, or a field of `m` points at a model the package declares.
    fn means_the_package(&self, m: &Manifest, r: &Requirement, other: &Manifest) -> bool {
        let program = self
            .builtin
            .iter()
            .find(|b| b.id == r.id)
            .map(|b| Version::parse(&b.meta.version).unwrap_or_else(|_| self.core_version()));
        !program.is_some_and(|v| r.req.matches(&v))
            || m.model
                .iter()
                .flat_map(|x| &x.field)
                .filter_map(|f| f.to.as_deref())
                .any(|to| other.model.iter().any(|x| x.name == to))
    }

    /// Why a package may not be registered because of a package it needs: that one is installed and
    /// this version of obop never loads it, because the program has taken its id or the name of one
    /// of its models (or it needs such a package itself). Loaded all the same, the package would
    /// point at the records and commands of something that is not there, or at the module that has
    /// the name now. `None` when every package it needs can load; a dependency that this installer
    /// has registered is asked nothing, so the order of a load or an update does not matter.
    fn needs_refused(&self, m: &Manifest, seen: &mut BTreeSet<String>) -> Option<String> {
        if !seen.insert(m.module.id.clone()) {
            return None;
        }
        m.requirements().iter().find_map(|r| {
            if self.is_ours(&r.id) {
                return None;
            }
            let stored = self.backend.get(TABLE, &r.id).ok().flatten()?;
            let other = Self::installed_manifest(&r.id, &stored)?;
            let why = if self.reserves_id(&r.id) {
                if !self.means_the_package(m, r, &other) {
                    return None;
                }
                format!(
                    "a built-in module of this version of obop has the id `{}`",
                    r.id
                )
            } else if let Some(x) = other.model.iter().find(|x| self.is_reserved(&x.name)) {
                format!(
                    "this version of obop has taken the name of its model `{}`",
                    shown_name(&x.name)
                )
            } else {
                self.needs_refused(&other, seen)?
            };
            Some(needs_not_loaded(&r.id, &why))
        })
    }

    /// After the installed set changed through another process (a sync) or this one: make what is
    /// registered here what a restart would register, for the packages that depend on a module
    /// that is switched off (D98 C3). `register` decides this for the package it is given, and a
    /// sync gives it only the packages whose record changed; a package that needs a package that
    /// changed was not given, so it stayed registered when its dependency stopped loading (it
    /// needs the module now) and stayed away when its dependency started to (it does not need the
    /// module now). The answer depends only on what is stored, so one pass is enough. The same
    /// holds for a package that was held back because one it needs is refused (`needs_refused`). A
    /// build with no module that is off, over a store where nothing is held back, does nothing here.
    pub(crate) fn settle_switched_off(&self, d: &Dispatcher) {
        let nothing_held = self
            .held_off
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty();
        if self.kept_ids.is_empty() && nothing_held {
            return;
        }
        let stored = self.stored();
        let manifests: BTreeMap<String, Manifest> = stored
            .iter()
            .filter_map(|(k, f)| Self::installed_manifest(k, f).map(|m| (k.clone(), m)))
            .collect();
        for (id, f) in &stored {
            let Some(m) = manifests.get(id) else { continue };
            let why = self
                .switched_off_in(m, &manifests, &mut BTreeSet::new())
                .or_else(|| self.needs_refused(m, &mut BTreeSet::new()));
            match (self.is_ours(id), why) {
                (true, Some(why)) => {
                    self.unregister(d, id);
                    self.held_off
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(id.clone());
                    eprintln!("could not load installed module {id}: {why}");
                    self.note_failure(id, &why);
                }
                // Not loaded for this reason, and the reason has changed: say the new one.
                (false, Some(why)) if self.is_held_off(id) => self.note_failure(id, &why),
                // Not loaded for this reason, and it is gone: load it, as a restart would.
                (false, None) if self.is_held_off(id) => {
                    if let Err(e) = self.register_stored(id, f) {
                        eprintln!("could not load installed module {id}: {e}");
                    }
                }
                _ => {}
            }
        }
    }

    fn is_held_off(&self, id: &str) -> bool {
        self.held_off
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    fn register_stored(&self, id: &str, stored: &Fields) -> Result<(), String> {
        let r = Self::stored_manifest(id, stored).and_then(|m| {
            m.to_module_installed()
                .and_then(|module| self.register(&m, &module))
        });
        if let Err(e) = &r {
            self.note_failure(id, e);
        }
        r
    }

    fn register(&self, m: &Manifest, module: &Module) -> Result<(), String> {
        // A model name that a model registered before any package already has (every built-in
        // model: the branding, the log of security events, the settings, the accounts, the devices
        // of mobile apps, the single sign-on provider ...), and the name of a table that the
        // program reads and writes itself (the accounts and their sessions, the package records ...),
        // is never given to a package. A package of that name would get the generated create,
        // update and delete over the table of the built-in model, which skip the checks, the lock
        // and the audit that its own commands make (nothing else may write the branding row or the
        // security log), or over the table of the accounts. So no package module is registered
        // with one, by any route: install, upgrade, rollback, undo, the sync with another process
        // and the load at start all come through here. (The plan refuses the name for an install
        // and an upgrade; this also catches a package stored before the name was taken, one that an
        // older process stored, and the manifest a rollback goes back to.) Nothing of the package
        // is touched, and the message says what to do. The id of the module is no exemption: a
        // stored package can carry any id, that of a module of the program included (a built-in
        // one, or one the binary registers itself such as the SIE exchange), and that is refused
        // too (it would be registered under the module's id and unregistered with the module's
        // commands at the next uninstall, upgrade or sync).
        // A package that needs a module that is compiled in and switched off, or a package that
        // needs one that does (D98 C3), is not registered, by any route: the load at start, the
        // sync with another process (which may have the module on) and the restore after a failed
        // upgrade or a rollback all come through here. Its record and data stay, and it loads
        // again when the module is switched on. The same for a package that needs one which this
        // version of obop does not load, because it has taken that one's id or a model name.
        if let Some(why) = self
            .needs_switched_off(m)
            .or_else(|| self.needs_refused(m, &mut BTreeSet::new()))
        {
            self.held_off
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(m.module.id.clone());
            return Err(why);
        }
        self.held_off
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&m.module.id);
        let d = self.d()?;
        match self.id_conflict(Some(&d), &module.id) {
            Some(IdConflict::Program) => return Err(builtin_id_refusal(&module.id)),
            Some(IdConflict::Registered) => return Err(registered_id_refusal(&module.id)),
            None => {}
        }
        if let Some(x) = module.models.iter().find(|x| self.is_reserved(x.name)) {
            return Err(if self.reserved.contains(x.name) {
                reserved_model_refusal(x.name)
            } else {
                route_prefix_refusal(x.name)
            });
        }
        // The set above was taken when the installer was made. The dispatcher knows the rest: a
        // model that another module has registered since (a built-in one bound late, or another
        // package) is that module's, and registering this package over it would replace its
        // definition, its groups and its data classes. A package is let register its own models
        // again (the load runs twice, a sync re-registers). That the module of its id is one this
        // installer made, and not one that anything else registered under the same id, was
        // settled above (`id_conflict`).
        if let Some((x, owner)) = module.models.iter().find_map(|x| {
            d.model_owner(x.name)
                .filter(|owner| *owner != module.id)
                .map(|owner| (x, owner))
        }) {
            return Err(owned_model_refusal(x.name, &owner));
        }
        // The tables of the typed models (D104) come first: a table that cannot be had refuses the
        // install or the update here, before anything is registered or taken away.
        d.prepare_layouts(module, &self.store)?;
        // Registers the generated commands and, from the transitions declared in the registry
        // metadata, the guards that govern state fields (D48). The id is the package's from here
        // on: a module of the program can no longer register under it (K57).
        let public = d.as_package(&module.id, || {
            d.register_crud(module, &self.store);
            crate::extensions::register(&d, module, m, &self.store);
            self.ours
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(module.id.clone());
            for model in &m.model {
                for a in &model.action {
                    d.register_transition(module, intern(&model.name), &a.name, &self.store);
                }
            }
            // Public exposure (D50) takes effect only once the models exist; the gate runs again.
            m.public_specs()
                .and_then(|specs| d.register_public(&m.module.id, specs))
        });
        if let Err(e) = public {
            self.unregister(&d, &m.module.id);
            return Err(e);
        }
        Ok(())
    }

    /// What the marketplace offers, by id. An unreachable marketplace offers nothing.
    pub fn offered(&self) -> BTreeMap<String, Listing> {
        self.market
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|l| (l.id.clone(), l))
            .collect()
    }

    /// The context the views and the resolver need.
    fn ctx_parts(
        &self,
    ) -> (
        Version,
        BTreeMap<String, Manifest>,
        BTreeMap<String, Listing>,
    ) {
        (
            self.core_version(),
            self.installed_manifests(),
            self.offered(),
        )
    }

    fn with_ctx<R>(&self, f: impl FnOnce(&Ctx<'_>) -> R) -> R {
        let (core, installed, offered) = self.ctx_parts();
        f(&Ctx {
            core: &core,
            builtin: &self.builtin,
            installed: &installed,
            offered: &offered,
        })
    }

    /// Fetch and parse a marketplace package; it must satisfy the catalogue rules.
    fn fetch_market(&self, id: &str) -> Result<Manifest, String> {
        let text = self.market.fetch(id)?;
        let m = Manifest::parse(&text)?;
        if m.module.id != id {
            return Err(format!(
                "the marketplace answered {id} with the package {}",
                m.module.id
            ));
        }
        let problems = m.catalog_problems();
        if !problems.is_empty() {
            return Err(format!("marketplace package {id}: {}", problems.join("; ")));
        }
        Ok(m)
    }

    /// The plan for a request, without changing anything. `Err` when the request itself cannot
    /// be read (a manifest that does not parse, a package the marketplace does not have).
    pub fn plan(&self, req: Request<'_>) -> Result<(Plan, String), String> {
        let (root, source) = match req {
            Request::Manifest(t) => (Manifest::parse(t)?, "upload"),
            Request::Market(id) => (self.fetch_market(id)?, "marketplace"),
        };
        root.to_module()?;
        let offered: BTreeSet<String> = self.offered().into_keys().collect();
        let fetch = |id: &str| -> Result<Option<Manifest>, String> {
            if !offered.contains(id) {
                return Ok(None);
            }
            self.fetch_market(id).map(Some)
        };
        let world = World {
            core: self.core_version(),
            builtin: self
                .builtin
                .iter()
                .map(|m| {
                    (
                        m.id.clone(),
                        m.models.iter().map(|x| x.name.to_string()).collect(),
                    )
                })
                .collect(),
            installed: self.installed_manifests(),
            market: &fetch,
            registered: &|m| self.d().is_ok_and(|d| d.has_model(m)),
        };
        let mut plan = resolve::plan_install(&world, &root, source);
        // The ids of the modules of the program, the models of the built-in modules, every model
        // registered before any package and the tables of the program may not be taken, nor may a
        // model another module has registered (an installed package's, say), by an install or by
        // an upgrade that adds one. A package may keep the models of the module it has itself
        // (an upgrade); a module of its id that this installer did not make is blocked by its id.
        let dispatcher = self.d().ok();
        for s in &plan.steps {
            if s.action == StepAction::Skip {
                continue;
            }
            plan.warnings
                .extend(crate::extensions::review(&s.manifest, &*self.backend)?);
            match self.id_conflict(dispatcher.as_deref(), &s.id) {
                Some(IdConflict::Program) => plan.blockers.push(resolve::Blocker {
                    module: s.id.clone(),
                    kind: "builtin",
                    message: format!("{} is a built-in module and is part of the core", s.id),
                }),
                Some(IdConflict::Registered) => plan.blockers.push(resolve::Blocker {
                    module: s.id.clone(),
                    kind: "conflict",
                    message: format!("a module with the id {} is already registered", s.id),
                }),
                None => {}
            }
            for m in &s.manifest.model {
                let held_by_another = dispatcher
                    .as_ref()
                    .and_then(|d| d.model_owner(m.name.as_str()))
                    .is_some_and(|owner| owner != s.id);
                if self.is_reserved(m.name.as_str()) || held_by_another {
                    plan.blockers.push(resolve::Blocker {
                        module: s.id.clone(),
                        kind: "conflict",
                        message: format!("model {} already exists", m.name),
                    });
                }
            }
        }
        // What an upgrade does to the records already stored (D63).
        let installed = self.installed_manifests();
        let refused = std::cell::RefCell::new(None::<String>);
        let count = |model: &str| match self.backend.count(model) {
            Ok(n) => n,
            Err(e) => {
                refused.borrow_mut().get_or_insert(e);
                0
            }
        };
        let mut data = Vec::new();
        for s in &plan.steps {
            if s.action != StepAction::Upgrade {
                continue;
            }
            if let Some(old) = installed.get(&s.id) {
                let mut dp = migrate::plan_data(old, &s.manifest, &count);
                // The plan says how many stored values a changed limit or format refuses (K46,
                // U18).
                migrate::count_stored_breaches(&mut dp, &s.manifest, &*self.backend)
                    .map_err(|e| format!("the stored values of {} could not be read: {e}", s.id))?;
                data.push((s.id.clone(), dp));
            }
        }
        // A plan made with a count the store refused would miss the data that blocks it.
        if let Some(e) = refused.into_inner() {
            return Err(format!("the records of a module could not be counted: {e}"));
        }
        for (id, dp) in data {
            for b in &dp.blockers {
                plan.blockers.push(resolve::Blocker {
                    module: id.clone(),
                    kind: "data",
                    message: b.clone(),
                });
            }
            plan.warnings
                .extend(dp.warnings.iter().map(|w| format!("{id}: {w}")));
            plan.data.insert(id, dp);
        }
        Ok((plan, root.module.id))
    }

    /// `module.stored_limits` (K46): for every field of a registered model held to a length, a bound
    /// or a format (the limits this instance enforces now, D90 and K45), how many records the model
    /// holds, how many of them hold a value outside those limits, and the longest stored text.
    /// `module` narrows it to the models of one module. Read-only; it reads every record of each
    /// model it looks at.
    pub fn stored_limits(&self, module: Option<&str>) -> Result<Vec<J>, String> {
        let d = self.d()?;
        let mut out = Vec::new();
        for model in d.model_names() {
            let owner = d.model_owner(&model).unwrap_or_default();
            if module.is_some_and(|m| m != owner) {
                continue;
            }
            let Some(def) = d.model_def(&model) else {
                continue;
            };
            for f in def.fields.iter().filter(|f| migrate::has_limits(f)) {
                let fit = migrate::stored_fit_of(&*self.backend, &model, f)?;
                let l = f.declared_limits();
                out.push(serde_json::json!({
                    "module": owner,
                    "model": model,
                    "field": f.name,
                    "max_length": f.effective_max_length(),
                    "min_length": f.effective_min_length(),
                    "min": l.min.map(|b| b.to_string()),
                    "max": l.max.map(|b| b.to_string()),
                    "pattern": f.effective_pattern().map(|p| p.name()),
                    "records": fit.records,
                    "outside": fit.outside,
                    "longest": fit.longest,
                }));
            }
        }
        if let Some(m) = module
            && out.is_empty()
            && !d.module_ids().iter().any(|x| x == m)
        {
            return Err(format!("no module {m}"));
        }
        Ok(out)
    }

    /// `module_plan.preview` as data: the plan with how each dependency stands.
    pub fn preview(&self, req: Request<'_>) -> Result<Value, String> {
        let (plan, root) = self.plan(req)?;
        Ok(self.with_ctx(|ctx| views::plan_value(&plan, &root, ctx, &[])))
    }

    /// Validate and install (or upgrade to a newer version of) a package, together with the
    /// dependencies it needs from the marketplace. `source` is `upload` or `marketplace`; `by`
    /// is the caller recorded for audit.
    pub fn install(&self, text: &str, source: &str, by: &str) -> Result<PackageInfo, String> {
        self.install_outcome(text, source, by).map(|o| o.root)
    }

    pub fn install_outcome(&self, text: &str, source: &str, by: &str) -> Result<Outcome, String> {
        let manifest = Manifest::parse(text)?;
        if source == "marketplace" {
            let problems = manifest.catalog_problems();
            if !problems.is_empty() {
                return Err(format!(
                    "marketplace package {}: {}",
                    manifest.module.id,
                    problems.join("; ")
                ));
            }
        }
        // Plan and apply under the lock: the plan is made against the installed set that the
        // apply then changes, with no other process in between.
        let _x = self.exclusive()?;
        let plan = self.plan(Request::Manifest(text))?.0;
        self.apply_plan_locked(&plan, &manifest.module.id, source, by)
    }

    pub fn install_from_marketplace(&self, id: &str, by: &str) -> Result<PackageInfo, String> {
        self.install_from_marketplace_outcome(id, by)
            .map(|o| o.root)
    }

    pub fn install_from_marketplace_outcome(&self, id: &str, by: &str) -> Result<Outcome, String> {
        let _x = self.exclusive()?;
        let (plan, root) = self.plan(Request::Market(id))?;
        self.apply_plan_locked(&plan, &root, "marketplace", by)
    }

    /// Update an installed package to the newer version the marketplace (the bundled catalogue
    /// or the configured one) offers, with whatever dependencies the plan needs (D63).
    pub fn update_outcome(&self, id: &str, by: &str) -> Result<Outcome, String> {
        let _x = self.exclusive()?;
        let have = self
            .installed_manifests()
            .remove(id)
            .ok_or_else(|| self.not_installed(id))?;
        let (plan, root) = self.plan(Request::Market(id))?;
        let offered = plan
            .steps
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.manifest.semver());
        if offered.as_ref().is_none_or(|o| *o <= have.semver()) {
            return Err(format!(
                "{id} {} is up to date: the marketplace offers nothing newer",
                have.module.version
            ));
        }
        self.apply_plan_locked(&plan, &root, "marketplace", by)
    }

    fn not_installed(&self, id: &str) -> String {
        if self.builtin.iter().any(|b| b.id == id) {
            format!("{id} is a built-in module; it is updated with the core (Settings, Updates)")
        } else {
            format!("{id} is not installed")
        }
    }

    /// Update every package that has a newer version the instance can take, one plan after the
    /// other (a dependency first when a dependent needs it). A package whose update is blocked
    /// stays where it is and is reported with the reason; the others still update.
    pub fn update_all(&self, by: &str) -> Result<UpdateAll, String> {
        let _x = self.exclusive()?;
        // A catalog that cannot be read offers nothing; say why instead of answering that nothing
        // was updated (a bundled package whose manifest or labels fail the gate names itself).
        if let Err(e) = self.market.list() {
            return Err(format!(
                "the catalog cannot be read, so nothing was updated: {e}"
            ));
        }
        let mut applied: Vec<(PackageInfo, StepAction)> = Vec::new();
        let mut skipped: BTreeMap<String, String> = BTreeMap::new();
        for _round in 0..=self.installed_manifests().len() {
            let offered = self.offered();
            let candidates: Vec<String> = self
                .installed_manifests()
                .iter()
                .filter(|(id, m)| {
                    offered
                        .get(*id)
                        .and_then(|l| Version::parse(&l.version).ok())
                        .is_some_and(|v| v > m.semver())
                })
                .map(|(id, _)| id.clone())
                .collect();
            let mut progress = false;
            for id in candidates {
                let plan = match self.plan(Request::Market(&id)) {
                    Ok((p, _)) => p,
                    Err(e) => {
                        skipped.insert(id, e);
                        continue;
                    }
                };
                if !plan.ok() {
                    skipped.insert(
                        id,
                        plan.blockers
                            .iter()
                            .map(|b| b.message.clone())
                            .collect::<Vec<_>>()
                            .join("; "),
                    );
                    continue;
                }
                match self.apply_plan_locked(&plan, &id, "marketplace", by) {
                    Ok(o) => {
                        skipped.remove(&id);
                        applied.extend(o.applied);
                        progress = true;
                    }
                    Err(e) => {
                        skipped.insert(id, e);
                    }
                }
            }
            if !progress {
                break;
            }
        }
        Ok(UpdateAll {
            applied,
            skipped: skipped.into_iter().collect(),
        })
    }

    /// Apply a plan that has no blockers. The root of an upload keeps `source` `upload`; every
    /// other step comes from the marketplace. The whole plan is one operation: the packages'
    /// records and every data migration they declare are written in one atomic batch, so a
    /// failure at any step, in this process or at the database, leaves the instance exactly as
    /// it was (D63).
    pub fn apply_plan(
        &self,
        plan: &Plan,
        root: &str,
        root_source: &str,
        by: &str,
    ) -> Result<Outcome, String> {
        let _x = self.exclusive()?;
        self.apply_plan_locked(plan, root, root_source, by)
    }

    /// The locks every change to the installed set holds: this process's, then the database's,
    /// so two server processes never change the installed set at once (D59).
    fn exclusive(&self) -> Result<Exclusive<'_>, String> {
        let process = self.apply.lock().unwrap_or_else(|e| e.into_inner());
        let database = self.backend.lock(LOCK).map_err(|e| {
            format!("another change to the modules is still running ({e}); try again in a moment")
        })?;
        Ok(Exclusive {
            _process: process,
            _database: database,
        })
    }

    fn apply_plan_locked(
        &self,
        plan: &Plan,
        root: &str,
        root_source: &str,
        by: &str,
    ) -> Result<Outcome, String> {
        if !plan.ok() {
            return Err(plan
                .blockers
                .iter()
                .map(|b| b.message.clone())
                .collect::<Vec<_>>()
                .join("; "));
        }
        let guarded = self.data_steps_of(plan)?;
        let receipt = self.run_gate(
            "module.upgrade",
            guarded
                .iter()
                .map(|(m, f, t, _)| format!("{m} {f}->{t}"))
                .collect(),
            guarded
                .iter()
                .flat_map(|(m, _, _, s)| s.iter().map(move |s| format!("{m}: {}", s.summary())))
                .collect(),
            by,
        )?;
        let backup = receipt.and_then(|r| r.backup_id);
        let mut last = String::new();
        for _ in 0..4 {
            match self.try_apply(plan, root, root_source, by, backup.as_deref()) {
                Ok(o) => return Ok(o),
                Err(Failure::Retry(why)) => last = why,
                Err(Failure::Refused(e)) => return Err(e),
            }
        }
        Err(format!(
            "records kept changing while the update ran ({last}); nothing was changed, try again"
        ))
    }

    fn try_apply(
        &self,
        plan: &Plan,
        root: &str,
        root_source: &str,
        by: &str,
        backup: Option<&str>,
    ) -> Result<Outcome, Failure> {
        let mut done: Vec<Undo> = Vec::new();
        let mut applied = Vec::new();
        let mut ops: Vec<Op> = Vec::new();
        let mut notes: Vec<(String, &'static str, String)> = Vec::new();
        for step in plan.work() {
            let source = if step.id == root {
                root_source
            } else {
                "marketplace"
            };
            match self.prepare_step(step, source, by, backup, &mut ops) {
                Ok((undo, info, note)) => {
                    done.push(undo);
                    notes.push((
                        step.id.clone(),
                        if step.action == StepAction::Upgrade {
                            "module_update"
                        } else {
                            "module_install"
                        },
                        note,
                    ));
                    applied.push((info, step.action));
                }
                Err(e) => {
                    let n = done.len();
                    self.unwind(done);
                    return Err(Failure::Refused(if n == 0 {
                        format!("{}: {e}", step.id)
                    } else {
                        format!(
                            "{}: {e}; the {n} step(s) before it were rolled back and nothing was installed",
                            step.id
                        )
                    }));
                }
            }
        }
        let ctx = obop_storage::ctx::current()
            .unwrap_or_else(|| obop_storage::WriteCtx::new(by, "system", "module.upgrade"));
        let applied_batch = {
            let _migration = obop_storage::ctx::scope(ctx.path("migration"));
            self.backend.apply_checked(&ops)
        };
        if let Err(e) = applied_batch {
            self.unwind(done);
            return Err(match e {
                ApplyError::Conflict { reason, .. } => Failure::Retry(reason),
                ApplyError::Storage(e) => {
                    Failure::Refused(format!("nothing was changed, the database refused it: {e}"))
                }
            });
        }
        // Tell the other server processes on this database that the installed set changed.
        self.note_local_change(
            &applied
                .iter()
                .map(|(i, _)| i.id.clone())
                .collect::<Vec<_>>(),
        );
        for (id, kind, note) in &notes {
            self.audit(by, kind, id, note);
        }
        let root_info = applied
            .iter()
            .find(|(i, _)| i.id == root)
            .map(|(i, _)| i.clone())
            .or_else(|| self.list().into_iter().find(|p| p.id == root))
            .ok_or_else(|| Failure::Refused(format!("{root} was not installed")))?;
        Ok(Outcome {
            root: root_info,
            applied,
            warnings: plan.warnings.clone(),
        })
    }

    /// One line in the audit log (`security_event`) about a change to the modules or the core.
    pub fn audit(&self, by: &str, kind: &str, subject: &str, detail: &str) {
        obop_commands::audit::record_event(&*self.backend, now(), subject, kind, by, detail);
    }

    /// Check one step of a plan, register the package in this process and add what the batch
    /// must write to `ops`: the package record and, for an upgrade, the data steps.
    fn prepare_step(
        &self,
        step: &resolve::Step,
        source: &str,
        by: &str,
        backup: Option<&str>,
        ops: &mut Vec<Op>,
    ) -> Result<(Undo, PackageInfo, String), String> {
        let manifest = &step.manifest;
        let module = manifest.to_module()?;
        let id = manifest.module.id.clone();
        if self.reserves_id(&id) {
            return Err(format!("{id} is a built-in module"));
        }
        let d = self.d()?;
        let existing = self.backend.get(TABLE, &id).map_err(|e| e.to_string())?;
        let mut data_steps: Vec<migrate::Step> = Vec::new();
        let mut note = format!("{} {}", id, manifest.module.version);
        let mut old_manifest: Option<Manifest> = None;
        if let Some(old) = &existing {
            let old_text = old.get("manifest").and_then(J::as_str).unwrap_or("");
            let old_v = old.get("version").and_then(J::as_str).unwrap_or("0.0.0");
            if step.action == StepAction::Upgrade
                && step.from_version.as_deref().is_some_and(|f| f != old_v)
            {
                return Err(format!(
                    "{id} is now {old_v}, but this plan was made for {}; another change got in first, plan again",
                    step.from_version.as_deref().unwrap_or("?")
                ));
            }
            let old_v = Version::parse(old_v).unwrap_or_else(|_| Version::new(0, 0, 0));
            if manifest.semver() <= old_v {
                return Err(format!(
                    "{id} {old_v} is installed; installing {} is not an upgrade",
                    manifest.module.version
                ));
            }
            let om = Manifest::parse_installed(old_text)
                .map_err(|e| format!("the installed copy: {e}"))?;
            let refused = std::cell::RefCell::new(None::<String>);
            let count = |m: &str| match self.backend.count(m) {
                Ok(n) => n,
                Err(e) => {
                    refused.borrow_mut().get_or_insert(e);
                    0
                }
            };
            let dp = migrate::plan_data(&om, manifest, &count);
            if let Some(e) = refused.into_inner() {
                return Err(format!("the records of a module could not be counted: {e}"));
            }
            if !dp.blockers.is_empty() {
                return Err(dp.blockers.join("; "));
            }
            data_steps = dp.steps;
            note = format!("{id} {old_v} -> {}", manifest.module.version);
            if !data_steps.is_empty() {
                note.push_str(&format!(
                    "; data: {}",
                    data_steps
                        .iter()
                        .map(migrate::Step::summary)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            old_manifest = Some(om);
        } else if step.action == StepAction::Upgrade {
            return Err(format!(
                "{id} is no longer installed; this plan was made for an upgrade, plan again"
            ));
        }
        for m in &module.models {
            if d.has_model(m.name) && existing.is_none() {
                return Err(format!("model {} already exists", m.name));
            }
        }
        // An uninstall keeps the data: a reinstall must find it in the shape of this version.
        if existing.is_none() {
            migrate::check_stored_shapes(&*self.backend, manifest)?;
        }
        for (at, to) in manifest.external_refs() {
            if !d.has_model(&to) {
                return Err(format!("{at} refers to model {to}, which is not installed"));
            }
        }
        // The rules of the models (effects, computed fields, access) are checked against the
        // models they use, now that the dependencies are registered.
        let look = |n: &str| d.model_def(n).map(Arc::new);
        let mut problems: Vec<String> = obop_registry::check_module_in(&module, &look)
            .iter()
            .map(|v| format!("{}: {}", v.path, v.problem))
            .collect();
        problems.extend(effect_target_problems(&d, &module));
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        let at = now();
        let mut f = Fields::new();
        f.insert("manifest".into(), J::from(manifest.text.as_str()));
        f.insert("version".into(), J::from(manifest.module.version.clone()));
        f.insert("source".into(), J::from(source));
        f.insert("installed_by".into(), J::from(by));
        f.insert("installed_at".into(), J::from(at));
        if let (Some(old), Some(om)) = (&existing, &old_manifest) {
            // Keep the way back: the version this one replaces, and what undoes the data steps.
            let (inverse, irreversible) = migrate::inverse(&data_steps);
            f.insert("updated_at".into(), J::from(at));
            f.insert(
                "previous_manifest".into(),
                old.get("manifest").cloned().unwrap_or(J::Null),
            );
            f.insert(
                "previous_version".into(),
                J::from(om.module.version.clone()),
            );
            f.insert(
                "previous_source".into(),
                old.get("source").cloned().unwrap_or(J::from("upload")),
            );
            f.insert(
                "rollback_steps".into(),
                J::Array(inverse.iter().map(migrate::Step::to_json).collect()),
            );
            f.insert(
                "irreversible".into(),
                J::Array(irreversible.into_iter().map(J::from).collect()),
            );
        }
        if existing.is_some() {
            self.unregister(&d, &id);
        }
        if let Err(e) = self.register(manifest, &module) {
            if let Some(old) = &existing {
                self.reregister(&id, old);
            }
            return Err(e);
        }
        let undo = Undo {
            id: id.clone(),
            previous: existing.clone(),
        };
        // The data steps read the records now; the batch checks that none changed before it
        // commits.
        match migrate::build_ops(&*self.backend, &data_steps) {
            Ok(mut data_ops) => ops.append(&mut data_ops),
            Err(e) => {
                self.unwind(vec![undo]);
                return Err(e);
            }
        }
        // One ledger row per data step, in the same batch (OBR-DAT-051).
        if let Some(om) = &old_manifest {
            ops.extend(Self::ledger_ops(
                &id,
                &om.module.version,
                &manifest.module.version,
                false,
                &data_steps,
                by,
                backup,
            ));
            if let (Some(b), false) = (backup, data_steps.is_empty()) {
                note.push_str(&format!("; backup {b}"));
            }
        }
        ops.push(if existing.is_some() {
            Op::Put {
                model: TABLE.into(),
                id: id.clone(),
                fields: f,
            }
        } else {
            Op::Insert {
                model: TABLE.into(),
                id: id.clone(),
                fields: f,
            }
        });
        Ok((
            undo,
            Self::info(manifest, source, Some(at), Some(by.to_string())),
            note,
        ))
    }

    /// The ledger rows for the data steps of one package upgrade or rollback.
    fn ledger_ops(
        module: &str,
        from: &str,
        to: &str,
        rollback: bool,
        steps: &[migrate::Step],
        by: &str,
        backup: Option<&str>,
    ) -> Vec<Op> {
        let summaries: Vec<String> = steps.iter().map(migrate::Step::summary).collect();
        let view: Vec<obop_migrate::ledger::PackageStep> = steps
            .iter()
            .zip(&summaries)
            .map(|(s, summary)| obop_migrate::ledger::PackageStep {
                op: &s.op,
                model: &s.model,
                field: &s.field,
                to: s.to.as_deref(),
                value: s.value.as_ref(),
                summary,
            })
            .collect();
        obop_migrate::ledger::package_entries(module, from, to, rollback, &view, by, backup)
            .iter()
            .map(obop_migrate::Entry::insert)
            .collect()
    }

    /// Put the registration of a stored package back (after a failed upgrade or a rollback).
    pub(crate) fn reregister(&self, id: &str, stored: &Fields) {
        if let Err(e) = self.register_stored(id, stored) {
            eprintln!("could not restore module {id}: {e}");
        }
    }

    /// Register a stored package that another process changed (a sync). A failure is logged in the
    /// words of the start (`could not load installed module ...`), so one search finds both.
    pub(crate) fn load_changed(&self, id: &str, stored: &Fields) {
        if let Err(e) = self.register_stored(id, stored) {
            eprintln!(
                "could not load installed module {id}: {e} (after a change made through another process)"
            );
        }
    }

    fn note_failure(&self, id: &str, why: &str) {
        self.failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string(), why.to_string());
    }

    /// Take back what this process registered for steps that were never committed.
    fn unwind(&self, done: Vec<Undo>) {
        for u in done.into_iter().rev() {
            if let Ok(d) = self.d() {
                self.unregister(&d, &u.id);
            }
            if let Some(f) = u.previous {
                self.reregister(&u.id, &f);
            }
        }
    }

    /// Go back to the version before the last update (D63). Possible while the update left the
    /// data in a shape the older version reads: renames are reversed, fields the update added are
    /// kept (the older version ignores them), and an update that deleted a field's values is
    /// refused (restore the backup instead). The older version must still fit the core, its own
    /// dependencies, and every installed package that depends on this one.
    pub fn rollback(&self, id: &str, by: &str) -> Result<PackageInfo, String> {
        let _x = self.exclusive()?;
        let mut last = String::new();
        for _ in 0..4 {
            match self.try_rollback(id, by) {
                Ok(p) => return Ok(p),
                Err(Failure::Retry(why)) => last = why,
                Err(Failure::Refused(e)) => return Err(e),
            }
        }
        Err(format!(
            "records kept changing while the rollback ran ({last}); nothing was changed, try again"
        ))
    }

    /// Why `id` cannot go back. `None` when it can.
    pub fn rollback_blocker(&self, id: &str) -> Option<String> {
        let stored = self.backend.get(TABLE, id).ok().flatten()?;
        self.rollback_check(id, &stored).err()
    }

    fn rollback_check(&self, id: &str, stored: &Fields) -> Result<Manifest, String> {
        let Some(prev_text) = stored.get("previous_manifest").and_then(J::as_str) else {
            return Err(format!(
                "{id} has no earlier version to go back to: it was installed at this version, or it was already rolled back"
            ));
        };
        let irreversible: Vec<&str> = stored
            .get("irreversible")
            .and_then(J::as_array)
            .map(|a| a.iter().filter_map(J::as_str).collect())
            .unwrap_or_default();
        if !irreversible.is_empty() {
            return Err(format!(
                "the update of {id} deleted data ({}), so the older version cannot be restored by rolling back; restore the backup taken before the update",
                irreversible.join("; ")
            ));
        }
        let prev =
            Manifest::parse_installed(prev_text).map_err(|e| format!("the earlier copy: {e}"))?;
        let core = self.core_version();
        let pv = prev.semver();
        if !prev.core_req().matches(&core) {
            return Err(format!(
                "{id} {pv} needs core {}, but this instance runs {core}",
                prev.core_req()
            ));
        }
        let installed = self.installed_manifests();
        for r in prev.requirements() {
            let have = if self.builtin.iter().any(|b| b.id == r.id) {
                Some(core.clone())
            } else {
                installed.get(&r.id).map(Manifest::semver)
            };
            match have {
                None => {
                    return Err(format!(
                        "{id} {pv} needs {} {}, which is not installed",
                        r.id, r.req
                    ));
                }
                Some(v) if !r.req.matches(&v) => {
                    return Err(format!(
                        "{id} {pv} needs {} {}, but {v} is installed",
                        r.id, r.req
                    ));
                }
                _ => {}
            }
        }
        for (other, m) in &installed {
            for r in m.requirements() {
                if r.id == id && !r.req.matches(&pv) {
                    return Err(format!(
                        "rolling {id} back to {pv} would break {other}, which needs {id} {}",
                        r.req
                    ));
                }
            }
        }
        Ok(prev)
    }

    fn try_rollback(&self, id: &str, by: &str) -> Result<PackageInfo, Failure> {
        // A stored record can carry any id. Rolling back one with the id of a module of the program
        // would unregister the commands of that module before the registration of the older version
        // is refused (`register` does), and the module would stay without them.
        let d = self.d().map_err(Failure::Refused)?;
        match self.id_conflict(Some(&d), id) {
            Some(IdConflict::Program) => {
                return Err(Failure::Refused(format!("{id} is a built-in module")));
            }
            Some(IdConflict::Registered) => {
                return Err(Failure::Refused(registered_id_refusal(id)));
            }
            None => {}
        }
        let stored = self
            .backend
            .get(TABLE, id)
            .map_err(|e| Failure::Refused(e.to_string()))?
            .ok_or_else(|| Failure::Refused(self.not_installed(id)))?;
        self.rollback_check(id, &stored).map_err(Failure::Refused)?;
        let prev_text = stored
            .get("previous_manifest")
            .and_then(J::as_str)
            .unwrap_or("");
        let source = stored
            .get("previous_source")
            .and_then(J::as_str)
            .unwrap_or("upload")
            .to_string();
        let current_v = stored.get("version").and_then(J::as_str).unwrap_or("?");
        let inverse: Vec<migrate::Step> = stored
            .get("rollback_steps")
            .and_then(J::as_array)
            .map(|a| a.iter().filter_map(migrate::Step::from_json).collect())
            .unwrap_or_default();
        let prev = Self::with_bundled_labels(prev_text, &source).map_err(Failure::Refused)?;
        if prev.module.id != id {
            return Err(Failure::Refused(key_mismatch_refusal(id, &prev.module.id)));
        }
        // The way back is read from the stored record and replayed on whatever model it names, so
        // it is held to what the update wrote: the manifest rule keeps a data step to the models
        // the package declares, so a step on a model of neither version, or on a model that was
        // there before any package, is not one this package made. It is refused before anything
        // is touched; a stored record cannot make a rollback rewrite the branding row (or any
        // other model that is not the package's).
        let current = stored
            .get("manifest")
            .and_then(J::as_str)
            .and_then(|t| Manifest::parse_installed(t).ok());
        let declares = |model: &str| {
            prev.model
                .iter()
                .chain(current.iter().flat_map(|c| c.model.iter()))
                .any(|x| x.name == model)
        };
        if let Some(s) = inverse
            .iter()
            .find(|s| self.is_reserved(&s.model) || !declares(&s.model))
        {
            return Err(Failure::Refused(format!(
                "the way back stored for {id} has a data step on the model `{}`, which is not a model of {id}, so nothing was changed. The record was not written by this version of obop; restore the backup taken before the update instead",
                shown_name(&s.model)
            )));
        }
        // The version being put back was installed once: it may have a name that is reserved now.
        let prev_module = prev.to_module_installed().map_err(Failure::Refused)?;
        let receipt = self
            .run_gate(
                "module.rollback",
                if inverse
                    .iter()
                    .any(|s| holds_records(self.backend.count(&s.model)))
                {
                    vec![format!("{id} {current_v}->{}", prev.module.version)]
                } else {
                    Vec::new()
                },
                inverse
                    .iter()
                    .filter(|s| holds_records(self.backend.count(&s.model)))
                    .map(|s| format!("{id}: {}", s.summary()))
                    .collect(),
                by,
            )
            .map_err(Failure::Refused)?;
        let backup = receipt.and_then(|r| r.backup_id);
        let at = now();
        let mut f = Fields::new();
        f.insert("manifest".into(), J::from(prev_text));
        f.insert("version".into(), J::from(prev.module.version.clone()));
        f.insert("source".into(), J::from(source.as_str()));
        f.insert("installed_by".into(), J::from(by));
        f.insert("installed_at".into(), J::from(at));
        f.insert("updated_at".into(), J::from(at));
        f.insert("rolled_back_from".into(), J::from(current_v));
        self.unregister(&d, id);
        if let Err(e) = self.register(&prev, &prev_module) {
            self.reregister(id, &stored);
            return Err(Failure::Refused(e));
        }
        let undo = Undo {
            id: id.to_string(),
            previous: Some(stored.clone()),
        };
        let mut ops = match migrate::build_ops(&*self.backend, &inverse) {
            Ok(o) => o,
            Err(e) => {
                self.unwind(vec![undo]);
                return Err(Failure::Refused(e));
            }
        };
        ops.extend(Self::ledger_ops(
            id,
            current_v,
            &prev.module.version,
            true,
            &inverse,
            by,
            backup.as_deref(),
        ));
        ops.push(Op::Put {
            model: TABLE.into(),
            id: id.to_string(),
            fields: f,
        });
        let ctx = obop_storage::ctx::current()
            .unwrap_or_else(|| obop_storage::WriteCtx::new(by, "system", "module.rollback"));
        let applied_batch = {
            let _migration = obop_storage::ctx::scope(ctx.path("migration"));
            self.backend.apply_checked(&ops)
        };
        if let Err(e) = applied_batch {
            self.unwind(vec![undo]);
            return Err(match e {
                ApplyError::Conflict { reason, .. } => Failure::Retry(reason),
                ApplyError::Storage(e) => {
                    Failure::Refused(format!("nothing was changed, the database refused it: {e}"))
                }
            });
        }
        self.note_local_change(&[id.to_string()]);
        self.audit(
            by,
            "module_rollback",
            id,
            &format!("{id} {current_v} -> {}", prev.module.version),
        );
        Ok(Self::info(&prev, &source, Some(at), Some(by.to_string())))
    }

    /// What stops `id` from being removed: the installed packages that need it.
    pub fn uninstall_blocker(&self, id: &str) -> Option<resolve::Blocker> {
        self.try_uninstall_blocker(id).ok().flatten()
    }

    /// As [`Installer::uninstall_blocker`], and a list of the installed packages that the store
    /// refused is an error: read as "nothing is installed" it said that nothing depends on `id`,
    /// and the package was removed from under the ones that need it.
    pub fn try_uninstall_blocker(&self, id: &str) -> Result<Option<resolve::Blocker>, String> {
        if self.reserves_id(id) {
            return Ok(Some(resolve::Blocker {
                module: id.into(),
                kind: "builtin",
                message: format!("{id} is a built-in module"),
            }));
        }
        let installed: BTreeMap<String, Manifest> = self
            .backend
            .list(TABLE)?
            .into_iter()
            .filter_map(|(id, f)| Self::installed_manifest(&id, &f).map(|m| (id, m)))
            .collect();
        Ok(resolve::uninstall_blocker(&installed, id))
    }

    /// The installed packages that need the stored package `id`, whose id a module of the program
    /// has, and not that module (`means_the_package`).
    fn needed_as_package(&self, id: &str, stored: &[(String, Fields)]) -> Vec<String> {
        let packages: Vec<Manifest> = stored
            .iter()
            .filter_map(|(k, f)| Self::installed_manifest(k, f))
            .collect();
        let Some(own) = packages.iter().find(|m| m.module.id == id) else {
            return Vec::new();
        };
        packages
            .iter()
            .filter(|m| {
                m.requirements()
                    .iter()
                    .any(|r| r.id == id && self.means_the_package(m, r, own))
            })
            .map(|m| m.module.id.clone())
            .collect()
    }

    /// Remove a package. Its commands disappear at once; its records stay in the database, so a
    /// reinstall brings them back. Refused while another installed package depends on it.
    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        self.uninstall_as(id, "operator")
    }

    pub fn uninstall_as(&self, id: &str, by: &str) -> Result<(), String> {
        let _x = self.exclusive()?;
        if self.reserves_id(id) {
            // The id is a module of the program's. A record kept under it is not that module (the
            // load refuses it and `register` never made it ours), only a leftover of a package
            // stored before the id was taken or written around the installer: it can be removed,
            // and nothing is unregistered (the module is not the record's). With no record there
            // is only the module, and that is not for an uninstall. As for every package, the ones
            // that need it go first: they were held back with it, and without its record they
            // would be loaded against the module that has the id now.
            let stored = self.backend.list(TABLE)?;
            let needed_by = self.needed_as_package(id, &stored);
            if !needed_by.is_empty() {
                return Err(format!(
                    "{id} is required by {}; uninstall those first",
                    needed_by.join(", ")
                ));
            }
            if !self.backend.delete(TABLE, id)? {
                return Err(format!("{id} is a built-in module"));
            }
            self.note_local_change(&[id.to_string()]);
            self.audit(
                by,
                "module_uninstall",
                id,
                &format!("the record {id} removed; the built-in module {id} was not changed"),
            );
            return Ok(());
        }
        if let Some(b) = self.try_uninstall_blocker(id)? {
            return Err(b.message);
        }
        if !self.backend.delete(TABLE, id)? {
            return Err(format!("{id} is not installed"));
        }
        let d = self.d()?;
        self.unregister(&d, id);
        self.note_local_change(&[id.to_string()]);
        self.audit(
            by,
            "module_uninstall",
            id,
            &format!("{id} removed; its data stays"),
        );
        Ok(())
    }

    /// The instance-wide UI settings (theme, app order): one JSON object kept as text. For a
    /// display: settings the store would not give show as none.
    pub fn settings(&self) -> String {
        self.try_settings().unwrap_or_else(|_| "{}".into())
    }

    /// As [`Installer::settings`], and a refused read is an error: what a change is compared with
    /// (the audit line of a security setting says old and new) must not be "nothing".
    pub fn try_settings(&self) -> Result<String, String> {
        Ok(self
            .backend
            .get("obop_setting", "instance")?
            .and_then(|f| f.get("value").and_then(J::as_str).map(String::from))
            .unwrap_or_else(|| "{}".into()))
    }

    /// As `set_settings_as`, for the operator at the command line.
    pub fn set_settings(&self, text: &str) -> Result<(), String> {
        self.set_settings_as(text, "operator")
    }

    /// Store the settings. A change to anything under `security` (the two-factor policy and the
    /// like) is written to the security event log with who made it and the old and new value of
    /// each key that changed. Values that look like secrets are not written.
    pub fn set_settings_as(&self, text: &str, actor: &str) -> Result<(), String> {
        if text.len() > 64 * 1024 {
            return Err("settings are larger than 64 KiB".into());
        }
        let new: J = match serde_json::from_str::<J>(text) {
            Ok(v @ J::Object(_)) => v,
            _ => return Err("settings must be a JSON object".into()),
        };
        let old: J = serde_json::from_str(&self.try_settings()?).unwrap_or(J::Null);
        let mut f = Fields::new();
        f.insert("value".into(), J::from(text));
        if !self.backend.update("obop_setting", "instance", &f)? {
            self.backend.insert("obop_setting", "instance", &f)?;
        }
        for line in security_changes(&old["security"], &new["security"]) {
            obop_commands::audit::record_event(
                &*self.backend,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                "(instance)",
                "settings_change",
                actor,
                &line,
            );
        }
        Ok(())
    }

    /// Register every stored package again after a restart. Returns what failed. A package that
    /// no longer fits the running core still loads (its data is there); the module page marks
    /// it incompatible.
    pub fn load_installed(&self) -> Vec<(String, String)> {
        let mut failed = Vec::new();
        for (id, f) in self.stored() {
            if let Err(e) = self.register_stored(&id, &f) {
                failed.push((id, e));
            }
        }
        self.note_loaded();
        failed
    }

    /// The installed packages that this process has not loaded: their record is stored, and their
    /// models, commands and screens are not there. Empty means that nothing is missing. It is read
    /// from what is stored and what this installer has registered, not from a list kept at start,
    /// so it also holds what a sync with another process or a restore after a failed change could
    /// not load. A change made through another process is looked at first. Each process answers for
    /// itself. A store that cannot be read is an error, never an empty list.
    pub fn not_loaded(&self) -> Result<Vec<NotLoaded>, String> {
        // Not at the next throttled look: now.
        self.last_check_ms.store(0, Ordering::Release);
        self.sync_modules();
        // No install, upgrade or sync of this process is half way through while the list is made.
        let _no_change = self.apply.lock().unwrap_or_else(|e| e.into_inner());
        let stored = self.backend.list(TABLE)?;
        let failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<NotLoaded> = stored
            .into_iter()
            .filter(|(id, _)| !self.is_ours(id))
            .map(|(id, f)| {
                let text = |key: &str| f.get(key).and_then(J::as_str).unwrap_or("").to_string();
                NotLoaded {
                    name: Self::installed_manifest(&id, &f)
                        .map_or_else(|| id.clone(), |m| m.module.name),
                    version: text("version"),
                    reason: failures
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| NO_REASON.to_string()),
                    id,
                }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// The dependency tree of one module (`obop modules tree ID`), or of every installed package.
    /// A package that is only in the marketplace can be asked for by id too.
    pub fn tree(&self, id: Option<&str>) -> Result<String, String> {
        let (core, installed, offered) = self.ctx_parts();
        let mut out = String::new();
        let roots: Vec<String> = match id {
            Some(i) => vec![i.to_string()],
            None => installed.keys().cloned().collect(),
        };
        if roots.is_empty() {
            return Ok(format!(
                "no packages are installed; core {core} provides {}\n",
                self.builtin
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        for r in roots {
            let (version, license, core_req, deps, state) = if let Some(m) = installed.get(&r) {
                (
                    m.module.version.clone(),
                    m.module.license.clone(),
                    m.module.requires_core.clone(),
                    m.requirements(),
                    "installed",
                )
            } else if let Some(b) = self.builtin.iter().find(|b| b.id == r) {
                (
                    core.to_string(),
                    b.meta.license.clone(),
                    b.meta.requires_core.clone(),
                    Vec::new(),
                    "built in",
                )
            } else if let Some(l) = offered.get(&r) {
                (
                    l.version.clone(),
                    l.license.clone(),
                    l.requires_core.clone(),
                    l.stub()?.requirements(),
                    "marketplace, not installed",
                )
            } else {
                return Err(format!("no module {r} is installed or offered"));
            };
            let req = if core_req.is_empty() { "*" } else { &core_req };
            let ok = crate::semver::Req::parse(req).is_ok_and(|q| q.matches(&core));
            out.push_str(&format!(
                "{r} {version}  {}  [{state}]  core {req}: {} (running {core})\n",
                if license.is_empty() {
                    "no licence"
                } else {
                    &license
                },
                if ok { "ok" } else { "NOT COMPATIBLE" }
            ));
            let mut path = vec![r.clone()];
            self.tree_children(&deps, "", &mut path, &installed, &offered, &core, &mut out);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn tree_children(
        &self,
        deps: &[crate::manifest::Requirement],
        prefix: &str,
        path: &mut Vec<String>,
        installed: &BTreeMap<String, Manifest>,
        offered: &BTreeMap<String, Listing>,
        core: &Version,
        out: &mut String,
    ) {
        for (i, d) in deps.iter().enumerate() {
            let last = i + 1 == deps.len();
            let (branch, next) = if last {
                ("└── ", "    ")
            } else {
                ("├── ", "│   ")
            };
            let (status, children) = if self.builtin.iter().any(|b| b.id == d.id) {
                (
                    format!(
                        "built in, core {core}{}",
                        if d.req.matches(core) {
                            ""
                        } else {
                            " - NOT SATISFIED"
                        }
                    ),
                    Vec::new(),
                )
            } else if let Some(m) = installed.get(&d.id) {
                let v = m.semver();
                (
                    format!(
                        "installed {v}{}",
                        if d.req.matches(&v) {
                            ""
                        } else {
                            " - NOT SATISFIED"
                        }
                    ),
                    m.requirements(),
                )
            } else if let Some(l) = offered.get(&d.id) {
                (
                    format!("not installed, marketplace offers {}", l.version),
                    l.stub().map(|s| s.requirements()).unwrap_or_default(),
                )
            } else {
                ("MISSING".to_string(), Vec::new())
            };
            let cycle = path.contains(&d.id);
            out.push_str(&format!(
                "{prefix}{branch}{} {}  [{status}]{}\n",
                d.id,
                d.req,
                if cycle { "  (cycle)" } else { "" }
            ));
            if !cycle && !children.is_empty() {
                path.push(d.id.clone());
                self.tree_children(
                    &children,
                    &format!("{prefix}{next}"),
                    path,
                    installed,
                    offered,
                    core,
                    out,
                );
                path.pop();
            }
        }
    }

    /// Whether each installed package would still run on core `core`: its own core range, and
    /// the ranges it declares on built-in modules (which version with the core). A core update
    /// uses this to refuse, or warn about, packages that were not written for the new core
    /// (D63).
    pub fn core_compat(&self, core: &Version) -> Vec<CoreCompat> {
        self.installed_manifests()
            .into_iter()
            .map(|(id, m)| {
                let mut reasons = Vec::new();
                if !m.core_req().matches(core) {
                    reasons.push(format!(
                        "it supports core {}, not {core}",
                        m.module.requires_core
                    ));
                }
                for r in m.requirements() {
                    if self.builtin.iter().any(|b| b.id == r.id) && !r.req.matches(core) {
                        reasons.push(format!(
                            "it needs {} {}, which versions with the core ({core})",
                            r.id, r.req
                        ));
                    }
                }
                CoreCompat {
                    id,
                    name: m.module.name.clone(),
                    version: m.module.version.clone(),
                    requires_core: m.module.requires_core.clone(),
                    compatible: reasons.is_empty(),
                    reasons,
                }
            })
            .collect()
    }

    /// The installed packages for which the marketplace offers a newer version, with whether the
    /// update can be applied here now and why not.
    pub fn updates(&self) -> Vec<UpdateInfo> {
        let offered = self.offered();
        let mut out = Vec::new();
        for (id, m) in self.installed_manifests() {
            let Some(l) = offered.get(&id) else { continue };
            let Ok(v) = Version::parse(&l.version) else {
                continue;
            };
            if v <= m.semver() {
                continue;
            }
            let (ok, blockers, changelog) = match self.plan(Request::Market(&id)) {
                Ok((plan, _)) => (
                    plan.ok(),
                    plan.blockers.iter().map(|b| b.message.clone()).collect(),
                    plan.steps
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.manifest.module.changelog.clone())
                        .unwrap_or_default(),
                ),
                Err(e) => (false, vec![e], String::new()),
            };
            out.push(UpdateInfo {
                id,
                installed: m.module.version.clone(),
                available: l.version.clone(),
                ok,
                blockers,
                changelog,
            });
        }
        out
    }

    /// A plan as text, for the command line, and whether it can be applied.
    pub fn plan_text(&self, req: Request<'_>) -> Result<(String, bool), String> {
        let (plan, root) = self.plan(req)?;
        let mut out = format!("plan for {root} (core {})\n", self.core_version());
        for (n, s) in plan.steps.iter().enumerate() {
            let from = s
                .from_version
                .as_ref()
                .filter(|_| s.action == StepAction::Upgrade)
                .map(|f| format!(" from {f}"))
                .unwrap_or_default();
            out.push_str(&format!(
                "  {}. {:<8} {} {}{}  {}  ({})\n",
                n + 1,
                s.action.as_str(),
                s.id,
                s.version,
                from,
                if s.license.is_empty() {
                    "no licence"
                } else {
                    &s.license
                },
                s.reason
            ));
        }
        // A read-only model (D103, P2) is written by the account that holds its write group by
        // name and by nobody by hand, the administrator included. An installation or an upgrade
        // that brings one says so, so that it is read before it is confirmed.
        for st in plan.work() {
            let read_only: Vec<String> = st
                .manifest
                .model
                .iter()
                .filter(|m| m.read_only)
                .map(|m| format!("{} (written only by a holder of {})", m.name, m.write_group))
                .collect();
            if !read_only.is_empty() {
                out.push_str(&format!(
                    "  read-only models of {}: {}\n",
                    st.id,
                    read_only.join(", ")
                ));
            }
        }
        for st in plan.work().filter(|s| s.action == StepAction::Upgrade) {
            if !st.manifest.module.changelog.trim().is_empty() {
                out.push_str(&format!("  notes for {} {}:\n", st.id, st.version));
                for line in st.manifest.module.changelog.trim().lines() {
                    out.push_str(&format!("    {line}\n"));
                }
            }
            if let Some(d) = plan.data.get(&st.id) {
                for c in &d.changes {
                    out.push_str(&format!(
                        "  change {}: {}{}{}\n",
                        st.id,
                        c.detail,
                        if c.breaking { " [breaking]" } else { "" },
                        c.resolved_by
                            .as_ref()
                            .map_or(String::new(), |r| format!(" -> {r}")),
                    ));
                }
            }
            let installed = self.installed_manifests();
            for (pid, m) in &installed {
                if let Some(r) = m.requirements().into_iter().find(|r| r.id == st.id) {
                    out.push_str(&format!(
                        "  dependent {pid} {} supports {} {}: {}\n",
                        m.module.version,
                        st.id,
                        r.req,
                        if r.req.matches(&st.manifest.semver()) {
                            "ok"
                        } else {
                            "NOT SATISFIED"
                        }
                    ));
                }
            }
        }
        for w in &plan.warnings {
            out.push_str(&format!("  warning: {w}\n"));
        }
        for b in &plan.blockers {
            out.push_str(&format!("  BLOCKED [{}]: {}\n", b.kind, b.message));
        }
        Ok((out, plan.ok()))
    }

    /// The row of one module as `module.list` returns it.
    pub fn module_row(&self, p: &PackageInfo) -> Value {
        self.with_ctx(|ctx| self.module_row_in(p, ctx))
    }

    fn module_row_in(&self, p: &PackageInfo, ctx: &Ctx<'_>) -> Value {
        let mut m = BTreeMap::new();
        let mut put = |k: &str, v: Value| {
            m.insert(k.to_string(), v);
        };
        put("id", views::text(&p.id));
        put("name", views::text(&p.name));
        put("version", views::text(&p.version));
        put("description", views::text(&p.description));
        put("source", views::text(&p.source));
        put(
            "models",
            Value::List(p.models.iter().map(|x| views::text(x)).collect()),
        );
        put(
            "groups",
            Value::List(p.groups.iter().map(|x| views::text(x)).collect()),
        );
        put(
            "installed_at",
            p.installed_at.map_or(Value::Null, |t| Value::Int(t as i64)),
        );
        put(
            "installed_by",
            p.installed_by.as_deref().map_or(Value::Null, views::text),
        );
        put("contents", views::contents(&p.module));
        let blocker = if p.source == "builtin" {
            None
        } else {
            resolve::uninstall_blocker(ctx.installed, &p.id)
        };
        put(
            "uninstallable",
            Value::Bool(p.source != "builtin" && blocker.is_none()),
        );
        put(
            "uninstall_blockers",
            views::blockers_value(&blocker.into_iter().collect::<Vec<_>>()),
        );
        let mut warnings = Vec::new();
        if let Some(installed) = ctx.installed.get(&p.id) {
            warnings.extend(installed.warnings());
            match crate::extensions::review(installed, &*self.backend) {
                Ok(notes) => warnings.extend(notes),
                Err(_) => warnings.push("Extension grants could not be checked.".into()),
            }
        }
        put(
            "warnings",
            Value::List(warnings.iter().map(|x| views::text(x)).collect()),
        );
        views::put_meta(&mut m, &p.meta, &p.id, &p.version, ctx);
        m.insert("changelog".into(), views::text(&p.changelog));
        m.insert(
            "upgraded_at".into(),
            p.upgraded_at.map_or(Value::Null, |t| Value::Int(t as i64)),
        );
        let rb = p.rollback.as_ref();
        let rb_blocker = rb.and_then(|_| self.rollback_blocker(&p.id));
        m.insert(
            "rollback_version".into(),
            rb.map_or(Value::Null, |r| views::text(&r.version)),
        );
        m.insert(
            "rollback_available".into(),
            Value::Bool(rb.is_some() && rb_blocker.is_none()),
        );
        m.insert(
            "rollback_blocker".into(),
            rb_blocker.as_deref().map_or(Value::Null, views::text),
        );
        // What the update to the version on offer would do here (D63).
        let newer = matches!(m.get("update_available"), Some(Value::Text(_)));
        let (mut upd_notes, mut upd_ok, mut upd_blockers, mut upd_changes, mut upd_steps) = (
            String::new(),
            false,
            Value::List(vec![]),
            Value::List(vec![]),
            Value::List(vec![]),
        );
        if newer && p.source != "builtin" {
            match self.plan(Request::Market(&p.id)) {
                Ok((plan, _)) => {
                    upd_ok = plan.ok();
                    upd_blockers = views::blockers_value(&plan.blockers);
                    if let Some(step) = plan.steps.iter().find(|s| s.id == p.id) {
                        upd_notes = step.manifest.module.changelog.clone();
                    }
                    if let Some(d) = plan.data.get(&p.id) {
                        upd_changes =
                            Value::List(d.changes.iter().map(views::change_value).collect());
                        upd_steps = Value::List(
                            d.steps
                                .iter()
                                .map(|st| views::text(&st.summary()))
                                .collect(),
                        );
                    }
                }
                Err(e) => {
                    upd_blockers = Value::List(vec![Value::map([
                        ("module", views::text(&p.id)),
                        ("kind", views::text("unavailable")),
                        ("message", views::text(&e)),
                    ])]);
                }
            }
        }
        m.insert("update_changelog".into(), views::text(&upd_notes));
        m.insert("update_compatible".into(), Value::Bool(upd_ok));
        m.insert("update_blockers".into(), upd_blockers);
        m.insert("update_changes".into(), upd_changes);
        m.insert("update_migrations".into(), upd_steps);
        Value::Map(m)
    }

    /// Every module, built-in ones first, as `module.list` returns them.
    pub fn module_rows(&self) -> Value {
        self.with_ctx(|ctx| {
            Value::List(
                self.list()
                    .iter()
                    .map(|p| self.module_row_in(p, ctx))
                    .collect(),
            )
        })
    }

    /// The marketplace as `marketplace_listing.list` returns it: each listing with what it would
    /// take to install it here.
    pub fn listing_rows(&self) -> Result<Value, String> {
        let listings = self.market.list()?;
        let (core, installed, offered) = self.ctx_parts();
        let ctx = Ctx {
            core: &core,
            builtin: &self.builtin,
            installed: &installed,
            offered: &offered,
        };
        // Resolve against the listings alone (no fetch per row): a stub carries the metadata
        // the resolver needs.
        let stubs: BTreeMap<String, Manifest> = listings
            .iter()
            .filter_map(|l| l.stub().ok().map(|m| (l.id.clone(), m)))
            .collect();
        let fetch = |id: &str| -> Result<Option<Manifest>, String> { Ok(stubs.get(id).cloned()) };
        let world = World {
            core: core.clone(),
            builtin: self
                .builtin
                .iter()
                .map(|m| (m.id.clone(), Vec::new()))
                .collect(),
            installed: installed.clone(),
            market: &fetch,
            registered: &|_| false,
        };
        let rows = listings
            .iter()
            .map(|l| {
                let mut m = BTreeMap::new();
                let mut put = |k: &str, v: Value| {
                    m.insert(k.to_string(), v);
                };
                put("id", views::text(&l.id));
                put("name", views::text(&l.name));
                put("version", views::text(&l.version));
                put("description", views::text(&l.description));
                put("source", views::text("marketplace"));
                let have = installed.get(&l.id);
                put("installed", Value::Bool(have.is_some()));
                put(
                    "installed_version",
                    have.map_or(Value::Null, |h| views::text(&h.module.version)),
                );
                let (installable, blockers) = match stubs.get(&l.id) {
                    Some(stub) => {
                        let plan = resolve::plan_install(&world, stub, "marketplace");
                        (plan.ok(), plan.blockers)
                    }
                    None => (
                        false,
                        vec![resolve::Blocker {
                            module: l.id.clone(),
                            kind: "unavailable",
                            message: format!("the listing for {} is malformed", l.id),
                        }],
                    ),
                };
                put("installable", Value::Bool(installable));
                put("blockers", views::blockers_value(&blockers));
                let meta = ModuleMeta {
                    changelog: l.changelog.clone(),
                    version: l.version.clone(),
                    summary: l.summary.clone(),
                    author: l.author.clone(),
                    authors: l.authors.clone(),
                    license: l.license.clone(),
                    homepage: l.homepage.clone(),
                    repository: l.repository.clone(),
                    documentation: l.documentation.clone(),
                    support: l.support.clone(),
                    keywords: l.keywords.clone(),
                    categories: l.categories.clone(),
                    icon: l.icon.clone(),
                    requires_core: l.requires_core.clone(),
                    maturity: l.maturity.clone(),
                    dependencies: l
                        .dependencies
                        .iter()
                        .map(|(a, b)| (a.clone(), b.clone()))
                        .collect(),
                    supported_modules: l
                        .supported_modules
                        .iter()
                        .map(|(a, b)| (a.clone(), b.clone()))
                        .collect(),
                    ui: obop_registry::ModuleUi {
                        home: None,
                        launcher: l.launcher,
                    },
                    origin: Default::default(),
                };
                // For a listing, "update available" compares the installed version to the
                // offered one, which is this listing.
                views::put_meta(&mut m, &meta, &l.id, &l.version, &ctx);
                m.insert("changelog".into(), views::text(&l.changelog));
                let update = have
                    .filter(|h| h.semver() < Version::parse(&l.version).unwrap_or(h.semver()))
                    .map(|_| views::text(&l.version));
                m.insert("update_available".into(), update.unwrap_or(Value::Null));
                Value::Map(m)
            })
            .collect();
        Ok(Value::List(rows))
    }
}

fn s(v: &str) -> Value {
    Value::text(v)
}

/// What changed between two `security` objects, one line per key: `security.key: old -> new`.
/// Booleans, numbers and short plain strings are shown; anything under a key that looks like a
/// secret, and anything longer or structured, is only said to have changed.
pub(crate) fn security_changes(old: &J, new: &J) -> Vec<String> {
    let empty = serde_json::Map::new();
    let (o, n) = (
        old.as_object().unwrap_or(&empty),
        new.as_object().unwrap_or(&empty),
    );
    let mut keys: Vec<&String> = o.keys().chain(n.keys()).collect();
    keys.sort();
    keys.dedup();
    let show = |key: &str, v: Option<&J>| -> String {
        let lower = key.to_ascii_lowercase();
        let secretish = ["secret", "token", "password", "key", "credential"]
            .iter()
            .any(|w| lower.contains(w));
        match v {
            None | Some(J::Null) => "(unset)".into(),
            _ if secretish => "(hidden)".into(),
            Some(J::Bool(b)) => b.to_string(),
            Some(J::Number(x)) => x.to_string(),
            Some(J::String(s)) if s.chars().count() <= 60 && !s.chars().any(char::is_control) => {
                format!("{s:?}")
            }
            Some(_) => "(changed)".into(),
        }
    };
    keys.into_iter()
        .filter(|k| o.get(*k) != n.get(*k))
        .map(|k| {
            format!(
                "security.{k}: {} -> {}",
                show(k, o.get(k)),
                show(k, n.get(k))
            )
        })
        .collect()
}

fn caller(i: &BTreeMap<String, Value>) -> String {
    match i.get("_caller") {
        Some(Value::Text(t)) => t.clone(),
        _ => "unknown".into(),
    }
}

fn text(i: &BTreeMap<String, Value>, k: &str) -> Result<String, String> {
    match i.get(k) {
        Some(Value::Text(t)) => Ok(t.clone()),
        _ => Err(format!("missing {k}")),
    }
}

fn pkg_row(p: &PackageInfo) -> Value {
    Value::map([
        ("id", s(&p.id)),
        ("name", s(&p.name)),
        ("version", s(&p.version)),
        ("description", s(&p.description)),
        ("source", s(&p.source)),
        (
            "models",
            Value::List(p.models.iter().map(|x| s(x)).collect()),
        ),
        (
            "groups",
            Value::List(p.groups.iter().map(|x| s(x)).collect()),
        ),
    ])
}

/// What an install command returns: the module and every step of the plan that was applied.
fn outcome_row(o: &Outcome) -> Value {
    let Value::Map(mut m) = pkg_row(&o.root) else {
        unreachable!()
    };
    m.insert(
        "steps".into(),
        Value::List(
            o.applied
                .iter()
                .map(|(p, a)| {
                    Value::map([
                        ("id", s(&p.id)),
                        ("name", s(&p.name)),
                        ("version", s(&p.version)),
                        ("action", s(a.as_str())),
                    ])
                })
                .collect(),
        ),
    );
    m.insert(
        "warnings".into(),
        Value::List(o.warnings.iter().map(|w| s(w)).collect()),
    );
    Value::Map(m)
}

/// `without_dependencies` may only be false: a module cannot be installed without what it needs.
fn refuse_skipped_dependencies(i: &BTreeMap<String, Value>) -> Result<(), String> {
    if matches!(i.get("without_dependencies"), Some(Value::Bool(true))) {
        return Err(
            "required dependencies cannot be skipped: install them together with the module (they are listed by module_plan.preview)"
                .into(),
        );
    }
    Ok(())
}

/// What an action effect of `module` may not do: write a model that the module does not declare
/// and that is changed by its own commands only (the branding, the single sign-on provider, the
/// settings, the logs, and the records whose module refused effects, such as a connection, a
/// consent or a mail server). An effect writes a record the way the generated `create` and
/// `update` do and runs no guard of a module; those models have guards or an audit of their own,
/// which an effect would skip. The engine refuses the same writes again when the effect runs, so
/// a package stored before this check is held too.
fn effect_target_problems(d: &Dispatcher, module: &Module) -> Vec<String> {
    let own: BTreeSet<&str> = module.models.iter().map(|m| m.name).collect();
    let mut out = Vec::new();
    for model in &module.models {
        for command in &model.commands {
            for (n, e) in command.effects.iter().enumerate() {
                let target = e.model();
                if !own.contains(target) && d.has_model(target) && !d.effects_may_write(target) {
                    out.push(format!(
                        "{}.{}.{}: effect {} ({}) writes {target}, which is changed by its own commands only, so no action effect can write it",
                        module.id,
                        model.name,
                        command.name,
                        n + 1,
                        e.kind_name(),
                    ));
                } else if !own.contains(target)
                    && !obop_commands::sign::effect_may_write_from(target, &module.id)
                {
                    // Its guards act on the commands only (docs/ISSUES.md O35).
                    out.push(format!(
                        "{}.{}.{}: effect {} ({}) writes {target}, which only the actions of its own module may change",
                        module.id,
                        model.name,
                        command.name,
                        n + 1,
                        e.kind_name(),
                    ));
                }
            }
        }
    }
    out
}

/// Direct personal grant required to request and retrieve a business archive.
pub const EXPORT_OWNER: &str = "api.export_owner";

// Build this model before validating translations, including in the admin
// registry used by the installer. The application supplies the job handlers.
fn business_model() -> ModelDef {
    let field = |key, description| {
        FieldDef::new(key, description, DataClass::Internal, false, EXPORT_OWNER)
    };
    ModelDef {
        name: "business",
        description: "Private export of this business for the person holding api.export_owner",
        read_group: EXPORT_OWNER,
        write_group: EXPORT_OWNER,
        access: None,
        ext: obop_registry::ModelExt {
            commands_only: true,
            ..Default::default()
        },
        fields: vec![
            field("state", "running, ready or failed"),
            field("expires_at", "Time the download expires in UTC"),
            field("chunks", "Number of parts of the TAR file").kind(FieldKind::Number),
            field("part", "Zero-based part number").kind(FieldKind::Number),
            field("bytes", "Size of the TAR file in bytes").kind(FieldKind::Number),
            field("sha256", "SHA-256 of the entire TAR file"),
            field("data", "One part in base64, for the requesting person only"),
            field("wait", "Wait for completion in this process").kind(FieldKind::Bool),
        ],
        commands: vec![
            CommandDef::new(
                "export",
                "Start a private export with a fresh session. Pass wait=true for a local CLI call",
                EXPORT_OWNER,
            )
            .of_model(),
            CommandDef::new(
                "status",
                "Check an export by id with the session that requested it",
                EXPORT_OWNER,
            ),
            CommandDef::new(
                "download",
                "Read part of a ready TAR by id and zero-based part",
                EXPORT_OWNER,
            ),
        ],
    }
}

/// Registry metadata of the admin commands. The models are virtual: they have no stored
/// records of their own, only handlers.
pub fn admin_module() -> Module {
    let f =
        |name, description| FieldDef::new(name, description, DataClass::None, false, ADMIN_GROUP);
    let list = |name, description| f(name, description).kind(FieldKind::Text);
    // Catalogue fields shared by an installed module and a marketplace listing (D55).
    let catalogue = || {
        vec![
            list("summary", "One line about the module, shown on its card"),
            list("author", "Who publishes it"),
            list("authors", "All authors (a list)"),
            list(
                "license",
                "SPDX licence expression, LicenseRef-... or proprietary",
            ),
            list("license_kind", "spdx, custom, proprietary or none"),
            list(
                "license_url",
                "Link to the SPDX page of a single licence identifier",
            ),
            list("homepage", "Link to the module's home page"),
            list("repository", "Link to the source repository"),
            list("documentation", "Link to the documentation"),
            list("support", "Link to where support is given"),
            list("keywords", "Search keywords (a list)"),
            list(
                "categories",
                "Categories: finance, sales, supply-chain, people, services, marketing, productivity, platform, other",
            ),
            list("icon", "Name of a built-in icon"),
            list("maturity", "stable, beta or experimental"),
            list(
                "requires_core",
                "The core versions the module runs on, a semver requirement",
            ),
            f(
                "compatible",
                "Whether the running core satisfies requires_core",
            )
            .kind(FieldKind::Bool),
            list(
                "dependencies",
                "Dependencies with their requirement and how each stands (a list)",
            ),
            list(
                "supported_modules",
                "Optional integrations with their version requirements and compatibility (a list)",
            ),
            f(
                "launcher",
                "Whether the module has a standalone launcher app",
            )
            .kind(FieldKind::Bool),
            list(
                "dependents",
                "Ids of the installed modules that need this one (a list)",
            ),
            list(
                "update_available",
                "The newer version the marketplace offers, if any",
            ),
            list("changelog", "Release notes of this version"),
        ]
    };
    let mut module_fields = vec![
        f("name", "Display name"),
        f("version", "Installed version"),
        f("description", "What the module does"),
        f("source", "builtin, upload or marketplace"),
        f("models", "Models the module adds"),
        f("groups", "Permission groups the module uses"),
    ];
    module_fields.extend(catalogue());
    module_fields.extend([
        list(
            "installed_at",
            "When it was installed (Unix seconds); empty for built-in modules",
        ),
        list("installed_by", "Who installed it"),
        list(
            "upgraded_at",
            "When it was last upgraded (Unix seconds); empty if never",
        ),
        list(
            "rollback_version",
            "The version before the last update, if it is kept",
        ),
        f(
            "rollback_available",
            "Whether the last update can be undone now",
        )
        .kind(FieldKind::Bool),
        list(
            "rollback_blocker",
            "Why the last update cannot be undone, if it cannot",
        ),
        list(
            "update_changelog",
            "Release notes of the version on offer",
        ),
        f(
            "update_compatible",
            "Whether the version on offer can be installed here now",
        )
        .kind(FieldKind::Bool),
        list(
            "update_blockers",
            "What stops the update to the version on offer (a list)",
        ),
        list(
            "update_changes",
            "What the version on offer changes in the models: added, removed, retyped fields (a list)",
        ),
        list(
            "update_migrations",
            "The data steps the update would run, in words (a list)",
        ),
        list(
            "updated",
            "Result of upgrade_all: the modules that were updated (a list)",
        ),
        list(
            "skipped",
            "Result of upgrade_all: the modules whose update was blocked, with why (a list)",
        ),
        list(
            "stored_limits",
            "Result of stored_limits: per field held to a limit, the records, how many hold a value outside the limits, and the longest text (a list)",
        ),
        list(
            "not_loaded",
            "Result of not_loaded: the installed packages the answering process has not loaded, each with id, name, version and reason (a list)",
        ),
        list(
            "contents",
            "Models, fields, actions, approval steps and data classes the module declares",
        ),
        f("uninstallable", "Whether it can be removed now").kind(FieldKind::Bool),
        list(
            "uninstall_blockers",
            "What stops it from being removed (a list)",
        ),
        list(
            "warnings",
            "Notes that do not stop anything, such as a proprietary licence (a list)",
        ),
        list(
            "steps",
            "The modules to install or upgrade, dependencies first (a list)",
        ),
    ]);
    let mut listing_fields = vec![
        f("name", "Display name"),
        f("version", "Latest version"),
        f("description", "What the module does"),
        f("source", "Where the install came from"),
        f("models", "Models the module adds"),
        f("groups", "Permission groups the module uses"),
        f(
            "without_dependencies",
            "Must be false or absent: required dependencies cannot be skipped",
        )
        .kind(FieldKind::Bool),
    ];
    listing_fields.extend(catalogue());
    listing_fields.extend([
        f("installed", "Whether a version is installed").kind(FieldKind::Bool),
        list("installed_version", "The installed version, if any"),
        f("installable", "Whether it can be installed here now").kind(FieldKind::Bool),
        list("blockers", "What stops it from being installed (a list)"),
        list(
            "warnings",
            "Notes that do not stop anything, such as a proprietary licence (a list)",
        ),
        list(
            "steps",
            "The modules to install or upgrade, dependencies first (a list)",
        ),
    ]);
    let m = Module {
        id: "platform".into(),
        name: "Customize".into(),
        models: vec![
            ModelDef {
                name: "module",
                description: "An installed module: built in, uploaded or from the marketplace",
                read_group: ADMIN_GROUP,
                write_group: ADMIN_GROUP,
                access: None,
                fields: module_fields,
                commands: vec![
                    CommandDef::new(
                        "install",
                        "Install or upgrade a module from the text of its obop.toml, with the dependencies it needs",
                        ADMIN_GROUP,
                    )
                    .approval(),
                    CommandDef::new(
                        "uninstall",
                        "Remove a module; its data stays in the database. Refused while another module needs it",
                        ADMIN_GROUP,
                    )
                    .approval(),
                    CommandDef::new(
                        "upgrade",
                        "Update an installed module to the newer version the marketplace offers, with the dependencies the plan needs, in one atomic operation. Give id",
                        ADMIN_GROUP,
                    )
                    .approval(),
                    CommandDef::new(
                        "upgrade_all",
                        "Update every module that has a newer version this instance can take; a module whose update is blocked stays and is reported",
                        ADMIN_GROUP,
                    )
                    .approval(),
                    CommandDef::new(
                        "rollback",
                        "Put a module back to the version before its last update, when the data allows it. Give id",
                        ADMIN_GROUP,
                    )
                    .approval(),
                    CommandDef::new(
                        "not_loaded",
                        "Read-only: the installed packages that the answering process has not loaded, each with the reason, such as a module they need that is switched off. An empty list means that nothing is missing. The open health routes never say this",
                        ADMIN_GROUP,
                    ),
                    CommandDef::new(
                        "stored_limits",
                        "Read-only: for every field held to a length, a bound or a format, how many records there are, how many hold a value outside the limits enforced now (set or lowered after they were written), and the longest stored text. Give id to look at one module; it reads every record of each model",
                        ADMIN_GROUP,
                    ),
                ],
                ext: Default::default(),
            },
            crate::accounts::user_account_model(),
            crate::service_accounts::service_account_model(),
            crate::service_accounts::service_key_model(),
            crate::route_owner::route_owner_model(),
            crate::sso::sso_provider_model(),
            crate::sso::sso_grant_model(),
            crate::sso::google_sign_in_model(),
            // The instance branding (docs/spec/branding.md): `get`, `configure` and `clear`, bound
            // by `crate::brand::register`; no list, so it is not in `/api/meta`.
            crate::brand::instance_brand_model(),
            ModelDef {
                name: "marketplace_listing",
                description: "A module offered by the marketplace",
                read_group: ADMIN_GROUP,
                write_group: ADMIN_GROUP,
                access: None,
                fields: listing_fields,
                commands: vec![
                    CommandDef::new(
                        "install",
                        "Install a module from the marketplace by id, with the dependencies it needs, in one operation",
                        ADMIN_GROUP,
                    )
                    .approval(),
                ],
                ext: Default::default(),
            },
            ModelDef {
                name: "module_plan",
                description: "What installing a module would do here: the steps in order, blockers and warnings",
                read_group: ADMIN_GROUP,
                write_group: ADMIN_GROUP,
                access: None,
                fields: vec![
                    list("manifest", "Input: the text of an obop.toml to plan (or give id for a marketplace package)"),
                    f("ok", "Whether the plan has no blockers").kind(FieldKind::Bool),
                    list("root", "The module the plan is for"),
                    list("core_version", "The running core version"),
                    list("steps", "The modules to install or upgrade, dependencies first (a list)"),
                    list("blockers", "What stops it from being installed (a list)"),
                    list("warnings", "Notes that do not stop anything, such as a proprietary licence (a list)"),
                ],
                commands: vec![CommandDef::new(
                    "preview",
                    "Plan an install without doing it: the steps in order with versions and licences, blockers and warnings. Give id (marketplace) or manifest (obop.toml text)",
                    ADMIN_GROUP,
                )],
                ext: Default::default(),
            },
            ModelDef {
                name: "instance_update",
                description: "Updating the instance itself: the running and the newest core version, whether the installed modules fit it, and the request to the control plane that runs the upgrade",
                read_group: ADMIN_GROUP,
                write_group: ADMIN_GROUP,
                access: None,
                fields: vec![
                    list("version", "Input for start: the published version to update to"),
                    f(
                        "skip_backup",
                        "Input for start: set when you have your own backup and none can be taken here",
                    )
                    .kind(FieldKind::Bool),
                    list("mode", "managed (a control plane runs the upgrade) or self_hosted (commands to run yourself)"),
                    list("current_version", "The core version this instance runs"),
                    list("latest_version", "The newest published core version"),
                    f("update_available", "Whether a newer core version is published").kind(FieldKind::Bool),
                    list("feed", "Where the releases were read from"),
                    list("feed_error", "Why the feed could not be read, if it could not"),
                    list("checked_at", "When the feed was last read (Unix seconds; 0 before the first check)"),
                    list("releases", "Published releases, newest first, each with its notes, whether the installed modules fit it, and what blocks it (a list)"),
                    list("dropped", "Feed entries that were left out because they failed their integrity check (a list)"),
                    list("instructions", "The steps to update by hand (a list): each an id, an English text and its commands, one command each"),
                    list("backup_dir", "Where the backup before an update is written, if configured"),
                    list("state", "idle, requested, running, succeeded, failed or rolled_back"),
                    list("kind", "update or rollback"),
                    list("target_version", "The version the request moves to"),
                    list("from_version", "The version the request moves from"),
                    list("phase", "What the upgrade is doing right now"),
                    list("error", "Why the request failed or was rolled back"),
                    list("backup", "Path of the backup taken before the update"),
                    list("started_at", "When the request was made (Unix seconds)"),
                    list("started_by", "Who made the request"),
                    list("finished_at", "When it finished (Unix seconds)"),
                    f("can_rollback", "Whether the last update can be reversed through the control plane").kind(FieldKind::Bool),
                ],
                commands: vec![
                    CommandDef::new(
                        "check",
                        "Read the release feed and judge each newer release against the installed modules; includes the state of the last request",
                        ADMIN_GROUP,
                    ),
                    CommandDef::new(
                        "status",
                        "The state of the last update request, refreshed from the control plane while it runs, and the releases as the last check read them; the release feed is not asked",
                        ADMIN_GROUP,
                    ),
                    CommandDef::new(
                        "start",
                        "Update the instance to a published core version: takes a backup, then asks the control plane to run the upgrade. Give version",
                        ADMIN_GROUP,
                    )
                    .approval(),
                    CommandDef::new(
                        "rollback",
                        "Ask the control plane to put the instance back on the version before the last update",
                        ADMIN_GROUP,
                    )
                    .approval(),
                ],
                ext: Default::default(),
            },
            ModelDef {
                name: "setting",
                description: "Instance-wide settings as one JSON object: the theme, the app launcher layout, the security policy and others. Every person reads them, administrators write them; the token of a mobile app cannot read them",
                read_group: ANY_GROUP,
                write_group: ADMIN_GROUP,
                access: None,
                fields: vec![FieldDef::new(
                    "value",
                    "The settings as a JSON object",
                    DataClass::None,
                    false,
                    ANY_GROUP,
                )],
                commands: vec![],
                ext: Default::default(),
            },
            // Written by obop-auth (D53), append-only: only get, list and search exist.
            ModelDef {
                name: "security_event",
                description: "A sign-in security event: two-factor enrolment, passkeys, use of a recovery code, reset or lockout. Append-only",
                read_group: ADMIN_GROUP,
                write_group: ADMIN_GROUP,
                access: None,
                fields: vec![
                    f("user", "The account the event is about"),
                    f(
                        "kind",
                        "What happened: enrol_begin, enrol_confirm, disable, reset, recovery_regenerate, recovery_used, code_failed, lockout, limited_session, login_refused, password_change, password_change_failed, password_reset, sessions_revoked, user_disable, user_enable, settings_change, module_install, module_update, module_rollback, module_uninstall, instance_update_requested, instance_update_finished, instance_update_failed, instance_rollback_requested, oauth_authorize, oauth_denied, oauth_revoked, oauth_refresh_reuse, oauth_code_reuse, device_registered, device_renamed, device_revoked, device_limit, mileage_route_read, mileage_discard_stuck, passkey_register, passkey_rename, passkey_remove, passkey_used, passkey_login, passkey_failed, passkey_clone, passkey_passwordless, oidc_provider_configured, oidc_provider_cleared, oidc_bind, oidc_unbind, oidc_sso_only, oidc_start, oidc_login, oidc_refused, oidc_cancelled, oidc_error, sign_link_issued, sign_link_revoked, sign_link_restored, sign_copy_link_issued, sign_copy_link_revoked, sign_signed, sign_refused, plan_lost, user_create, user_groups, user_offboard, agent_token_issued, agent_token_revoked, drive_connected, drive_connect_failed, drive_disconnected, drive_import, drive_import_failed, drive_create, drive_create_failed, drive_upload, drive_upload_failed, plan_proposed, plan_approved, plan_rejected, plan_failed, plan_expired, migration_run, migration_rollback, drill_recorded, storage_attested, brand_configured, brand_cleared, mail_private_network, storage_index_dropped, service_account_created, service_account_groups, service_account_limits, service_account_disabled, service_account_enabled, service_account_retired, service_key_issued, service_key_imported, service_key_revoked, service_key_used, service_key_refused, setup_open, setup_refused, setup_complete, record_bulk_created, record_bulk_updated, record_bulk_deleted, schedule_created, schedule_paused, schedule_resumed, schedule_deleted, queue_paused, queue_resumed, job_revived, layout_applied, layout_reverted, module_erase, job_ran_as, job_account_refused, ai_autonomy_set, ai_configured, ai_turn, file_place_used, files_moved, export_requested, export_ready, export_failed, export_download, extension_started, extension_succeeded, extension_failed",
                    ),
                    f(
                        "actor",
                        "Who did it: the user, an administrator or the operator",
                    ),
                    // Personal: it may repeat a network address, a peer or forwarded lines (the
                    // sign door's entries), so an agent reads it as a token (O36, D40).
                    FieldDef::new(
                        "detail",
                        "A short note without any code or secret",
                        DataClass::Internal,
                        true,
                        ADMIN_GROUP,
                    ),
                    f("at", "When it happened, in UTC (RFC 3339)"),
                ],
                commands: vec![],
                ext: Default::default(),
            },
            // Written by the OAuth server when a mobile app signs in (the D64 amendment); its
            // commands are bound by `register_devices`.
            crate::devices::device_model(),
            // Written by bulk_create when a call gives a source key; get and search are bound by
            // `register_admin`.
            obop_commands::import_map::model_def(),
            // The approvals inbox (D97): the five commands run in the dispatcher, bound by
            // `register_admin`.
            obop_commands::plans::model_def(),
            business_model(),
        ],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Customize the instance: theme, apps, modules and the marketplace.",
            &["platform"],
            &["modules", "marketplace", "settings"],
            "customize",
            &[],
        ),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/de/platform.toml"),
        include_str!("../../../../packages/labels/fr/platform.toml"),
        include_str!("../../../../packages/labels/pl/platform.toml"),
        include_str!("../../../../packages/labels/fi/platform.toml"),
        include_str!("../../../../packages/labels/sv/platform.toml"),
        include_str!("../../../../packages/labels/es/platform.toml"),
    ])
}

/// Bind handlers for the admin commands. Called once at start-up.
pub fn register_admin(d: &Dispatcher, inst: &Arc<Installer>) {
    // The reader of the instance brand (docs/spec/branding.md, section 4): created here because this
    // runs in every composition and has the store; `Dispatcher::brand` hands it to whoever asks.
    d.install_brand(inst.backend.clone());
    let m = admin_module();
    crate::brand::register(d, &inst.backend, &m);
    crate::route_owner::register(d, &inst.backend, &m);
    d.register_plans(&m);
    let i = inst.clone();
    d.register(&m, "module", "list", Box::new(move |_| Ok(i.module_rows())));
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "get",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            let id = text(x, "id")?;
            i.list()
                .iter()
                .find(|p| p.id == id)
                .map(|p| i.module_row(p))
                .ok_or_else(|| format!("no module {id}"))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "install",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            refuse_skipped_dependencies(x)?;
            i.install_outcome(&text(x, "manifest")?, "upload", &caller(x))
                .map(|o| outcome_row(&o))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "uninstall",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            let id = text(x, "id")?;
            i.uninstall_as(&id, &caller(x))
                .map(|()| Value::map([("id", s(&id)), ("uninstalled", Value::Bool(true))]))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "upgrade",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            refuse_skipped_dependencies(x)?;
            i.update_outcome(&text(x, "id")?, &caller(x))
                .map(|o| outcome_row(&o))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "upgrade_all",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            let r = i.update_all(&caller(x))?;
            Ok(Value::map([
                (
                    "updated",
                    Value::List(
                        r.applied
                            .iter()
                            .map(|(p, a)| {
                                Value::map([
                                    ("id", s(&p.id)),
                                    ("name", s(&p.name)),
                                    ("version", s(&p.version)),
                                    ("action", s(a.as_str())),
                                ])
                            })
                            .collect(),
                    ),
                ),
                (
                    "skipped",
                    Value::List(
                        r.skipped
                            .iter()
                            .map(|(id, why)| Value::map([("id", s(id)), ("reason", s(why))]))
                            .collect(),
                    ),
                ),
            ]))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "rollback",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            i.rollback(&text(x, "id")?, &caller(x)).map(|p| pkg_row(&p))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "setting",
        "get",
        Box::new(move |_| {
            // A refused read is an error: shown as "{}" it was saved back by the settings page
            // over the theme, the app order and the security policy.
            Ok(Value::map([
                ("id", s("instance")),
                ("value", s(&i.try_settings()?)),
            ]))
        }),
    );
    let i = inst.clone();
    d.register(
        &m,
        "setting",
        "update",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            let v = text(x, "value")?;
            i.set_settings_as(&v, &caller(x))?;
            Ok(Value::map([("id", s("instance")), ("value", s(&v))]))
        }),
    );
    d.register_read_only(&m, "security_event", &inst.store);
    d.register_import_map(&m, &inst.store);
    let i = inst.clone();
    d.register(
        &m,
        "marketplace_listing",
        "list",
        Box::new(move |_| i.listing_rows()),
    );
    let i = inst.clone();
    d.register(
        &m,
        "marketplace_listing",
        "install",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            refuse_skipped_dependencies(x)?;
            i.install_from_marketplace_outcome(&text(x, "id")?, &caller(x))
                .map(|o| outcome_row(&o))
        }),
    );
    // Read-only (D98 C3): what is installed and not loaded here, and why.
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "not_loaded",
        Box::new(move |_| {
            let rows = i
                .not_loaded()?
                .into_iter()
                .map(|p| {
                    Value::map([
                        ("id", s(&p.id)),
                        ("name", s(&p.name)),
                        ("version", s(&p.version)),
                        ("reason", s(&p.reason)),
                    ])
                })
                .collect();
            Ok(Value::map([("not_loaded", Value::List(rows))]))
        }),
    );
    // Read-only (K46): the stored values that the limits enforced now refuse.
    let i = inst.clone();
    d.register(
        &m,
        "module",
        "stored_limits",
        Box::new(move |input| {
            let id = match input {
                Value::Map(x) => match x.get("id") {
                    Some(Value::Text(t)) if !t.is_empty() => Some(t.clone()),
                    _ => None,
                },
                _ => None,
            };
            let rows = i.stored_limits(id.as_deref())?;
            Ok(Value::map([(
                "stored_limits",
                Value::List(rows.iter().map(Value::from_json).collect()),
            )]))
        }),
    );
    // Read-only: what an install would do. Admin only; agents may read it freely.
    let i = inst.clone();
    d.register(
        &m,
        "module_plan",
        "preview",
        Box::new(move |input| {
            let Value::Map(x) = input else {
                return Err("expected an object".into());
            };
            match (x.get("manifest"), x.get("id")) {
                (Some(Value::Text(t)), _) => i.preview(Request::Manifest(t)),
                (_, Some(Value::Text(id))) => i.preview(Request::Market(id)),
                _ => Err(
                    "give either id (a marketplace package) or manifest (the text of an obop.toml)"
                        .into(),
                ),
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marketplace::Bundled;
    use obop_commands::{CallError, Principal, Surface, Vault};

    fn setup(store: &Store) -> (Arc<Dispatcher>, Arc<Installer>) {
        let d = Arc::new(Dispatcher::new());
        let inst = Installer::new(store.clone(), &d, vec![admin_module()], Arc::new(Bundled));
        register_admin(&d, &inst);
        (d, inst)
    }

    /// `setup` with a stand-in for the built-in Contacts module (`base`, the model `party`), for a
    /// package that depends on it (projects 0.6.0 names a customer).
    fn setup_with_base(store: &Store) -> (Arc<Dispatcher>, Arc<Installer>) {
        let d = Arc::new(Dispatcher::new());
        let base = Module {
            id: "base".into(),
            name: "Contacts".into(),
            models: vec![ModelDef {
                name: "party",
                description: "p",
                read_group: "base.user",
                write_group: "base.user",
                access: None,
                fields: vec![],
                commands: vec![],
                ext: Default::default(),
            }],
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: ModuleMeta::first_party("Contacts", &["sales"], &["contacts"], "contacts", &[]),
        };
        d.register_crud(&base, store);
        let inst = Installer::new(
            store.clone(),
            &d,
            vec![admin_module(), base],
            Arc::new(Bundled),
        );
        register_admin(&d, &inst);
        (d, inst)
    }

    fn admin() -> Principal {
        Principal::user("root", &[ADMIN_GROUP])
    }

    fn call(
        d: &Dispatcher,
        p: &Principal,
        id: &str,
        input: Value,
    ) -> Result<obop_commands::Response, CallError> {
        d.call(Surface::Rest, p, &mut Vault::new(), id, &input)
    }

    fn by_id(id: &str) -> Value {
        Value::map([("id", Value::text(id))])
    }

    fn id_of(r: &obop_commands::Response) -> String {
        match &r.value {
            Value::Map(m) => match &m["id"] {
                Value::Text(t) => t.clone(),
                _ => panic!(),
            },
            _ => panic!(),
        }
    }

    /// The reader of the instance brand (docs/spec/branding.md, section 4) is created by
    /// `register_admin`, which runs in every composition; a dispatcher that never ran it gives an
    /// inert one.
    #[test]
    fn register_admin_creates_the_reader_of_the_instance_brand() {
        assert!(Dispatcher::new().brand().is_inert());
        let store = Store::new();
        let (d, _) = setup(&store);
        let reader = d.brand();
        assert!(!reader.is_inert());
        assert!(
            Arc::ptr_eq(&reader, &d.brand()),
            "one reader for the dispatcher"
        );
        assert!(!reader.current().is_set(), "no row: the default brand");
        assert_eq!(reader.current().brand().name(), "obop");
    }

    /// The accent that the settings writer stores is the one the reader of the brand reads (the
    /// generated tile and the meta tag carry it): written through the writer's own path, read by
    /// the reader of the dispatcher, not by a row put together in the brand's own tests.
    #[test]
    fn the_theme_accent_written_by_the_settings_is_read_by_the_brand() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.set_settings(r##"{"theme":{"accent":"#c2410c"}}"##)
            .unwrap();
        // Through the uncached read, and through the cell of a reader that has not read yet.
        assert_eq!(
            d.brand().fresh().unwrap().shown().theme_accent(),
            Some("#c2410c")
        );
        assert_eq!(d.brand().current().theme_accent(), Some("#c2410c"));
        // A theme alone is no brand: the tile is drawn only once a row exists.
        let shown = d.brand().current();
        assert!(!shown.is_set());
        assert_eq!(shown.v(), "");
    }

    /// B7: a change to the `security` settings is logged with who made it and what changed.
    #[test]
    fn changes_to_the_security_settings_are_written_to_the_security_log() {
        let store = Store::new();
        let (d, _) = setup(&store);
        let upd = |v: &str| {
            call(
                &d,
                &admin(),
                "setting.update",
                Value::map([("value", Value::text(v))]),
            )
            .unwrap_or_else(|e| panic!("{e:?}"))
        };
        let log = || -> Vec<String> {
            store
                .backend()
                .list("security_event")
                .unwrap()
                .into_iter()
                .filter(|(_, f)| f["kind"] == "settings_change")
                .map(|(_, f)| {
                    format!(
                        "{} | {} | {}",
                        f["actor"].as_str().unwrap(),
                        f["user"].as_str().unwrap(),
                        f["detail"].as_str().unwrap()
                    )
                })
                .collect()
        };
        // Interface settings are not security settings: no event.
        upd(r##"{"theme":{"accent":"#123456"}}"##);
        assert!(log().is_empty());
        upd(r##"{"theme":{"accent":"#123456"},"security":{"require_mfa_for_admins":true}}"##);
        assert_eq!(
            log(),
            ["root | (instance) | security.require_mfa_for_admins: (unset) -> true"]
        );
        upd(r##"{"security":{"require_mfa_for_admins":false,"require_mfa_for_all":true}}"##);
        let l = log();
        assert_eq!(l.len(), 3, "{l:?}");
        assert!(l.contains(
            &"root | (instance) | security.require_mfa_for_admins: true -> false".to_string()
        ));
        assert!(l.contains(
            &"root | (instance) | security.require_mfa_for_all: (unset) -> true".to_string()
        ));
        // Saving the same security values again writes nothing.
        upd(
            r##"{"theme":{"accent":"#abcdef"},"security":{"require_mfa_for_admins":false,"require_mfa_for_all":true}}"##,
        );
        assert_eq!(log().len(), 3);
        // Nothing that looks like a secret is written, nor long or structured values.
        upd(
            r##"{"security":{"webhook_secret":"hunter2-hunter2","note":{"a":[1,2]},"session_hours":12}}"##,
        );
        let all = log().join("\n");
        assert!(!all.contains("hunter2"), "{all}");
        assert!(all.contains("security.webhook_secret: (unset) -> (hidden)"));
        assert!(all.contains("security.note: (unset) -> (changed)"));
        assert!(all.contains("security.session_hours: (unset) -> 12"));
        // The actor is the caller, and the log is readable by admins only.
        assert!(log().iter().all(|l| l.starts_with("root |")));
    }

    /// D53: the security event log is a model like any other for reading, and read-only.
    #[test]
    fn the_security_event_log_is_readable_by_admins_and_never_writable() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        let mut f = Fields::new();
        f.insert("user".into(), J::from("ada"));
        f.insert("kind".into(), J::from("sign_signed"));
        f.insert("detail".into(), J::from("address 203.0.113.9"));
        store.backend().insert("security_event", "001", &f).unwrap();
        let rows =
            |p: &Principal| call(&d, p, "security_event.list", Value::Map(Default::default()));
        let Ok(r) = rows(&admin()) else { panic!() };
        let Value::List(l) = r.value else { panic!() };
        assert_eq!(l.len(), 1);
        assert!(matches!(
            rows(&Principal::user("ada", &["base.user"])),
            Err(CallError::Forbidden(_))
        ));
        assert!(
            call(&d, &admin(), "security_event.get", by_id("001")).is_ok(),
            "get works"
        );
        for c in ["create", "update", "delete"] {
            assert!(
                matches!(
                    call(&d, &admin(), &format!("security_event.{c}"), by_id("001")),
                    Err(CallError::UnknownCommand(_))
                ),
                "{c} must not exist"
            );
        }
        let agent = Principal::agent("ada/agent", &[ADMIN_GROUP], &[ADMIN_GROUP]);
        let Ok(r) = rows(&agent) else {
            panic!("an agent scoped to the admin group may read it")
        };
        // ...but the detail, which may hold an address, only as a token (O36); a person reads it.
        let Value::List(l) = r.value else { panic!() };
        let Value::Map(row) = &l[0] else { panic!() };
        let Some(Value::Text(detail)) = row.get("detail") else {
            panic!("{row:?}")
        };
        assert!(detail.starts_with("DETAIL_"), "{detail}");
        assert_eq!(row.get("kind"), Some(&Value::text("sign_signed")));
        let Ok(r) = rows(&admin()) else { panic!() };
        let Value::List(l) = r.value else { panic!() };
        let Value::Map(row) = &l[0] else { panic!() };
        assert_eq!(row.get("detail"), Some(&Value::text("address 203.0.113.9")));
        // Nothing writes it through `create` or `update`, so the metadata states no limit for it
        // (K44 b), nor for the long list of a module's contents; a stored model keeps its limits.
        let limit = |model: &str, field: &str| {
            d.meta(Surface::Rest, &admin())
                .into_iter()
                .flat_map(|m| m.models)
                .find(|m| m.name == model)
                .and_then(|m| m.fields.into_iter().find(|f| f.name == field))
                .map(|f| f.max_length)
        };
        assert_eq!(limit("security_event", "detail"), Some(None));
        assert_eq!(limit("module", "contents"), Some(None));
        inst.install(
            include_str!("../../../../packages/fleet.toml"),
            "upload",
            "root",
        )
        .unwrap();
        assert_eq!(limit("fleet_vehicle", "plate"), Some(Some(2048)));
    }

    #[test]
    fn admin_installs_from_marketplace_and_the_surface_appears() {
        let store = Store::new();
        let (d, _) = setup(&store);
        let user = Principal::user("u", &["fleet.user", "fleet.manager"]);
        assert!(matches!(
            call(
                &d,
                &user,
                "fleet_vehicle.list",
                Value::Map(Default::default())
            ),
            Err(CallError::UnknownCommand(_))
        ));

        call(&d, &admin(), "marketplace_listing.install", by_id("fleet")).unwrap();
        let v = call(
            &d,
            &user,
            "fleet_vehicle.create",
            Value::map([
                ("plate", Value::text("ABC-123")),
                ("state", Value::text("available")),
                ("driver", Value::text("Dana Example")),
            ]),
        )
        .unwrap();
        let id = id_of(&v);
        call(&d, &user, "fleet_vehicle.dispatch", by_id(&id)).unwrap();
        // The state machine refuses a second dispatch.
        assert!(matches!(
            call(&d, &user, "fleet_vehicle.dispatch", by_id(&id)),
            Err(CallError::Handler(_))
        ));
        call(&d, &user, "fleet_vehicle.return_to_pool", by_id(&id)).unwrap();
    }

    #[test]
    fn installed_models_get_masking_and_field_rules_for_free() {
        let store = Store::new();
        let (d, _) = setup(&store);
        call(&d, &admin(), "marketplace_listing.install", by_id("fleet")).unwrap();
        let agent = Principal::agent("u/agent", &["fleet.user"], &["fleet.user"]);
        let owner = Principal::user("u", &["fleet.user", "fleet.manager"]);
        call(
            &d,
            &owner,
            "fleet_vehicle.create",
            Value::map([
                ("plate", Value::text("ABC-123")),
                ("driver", Value::text("Dana Example")),
            ]),
        )
        .unwrap();
        let r = call(
            &d,
            &agent,
            "fleet_vehicle.list",
            Value::Map(Default::default()),
        )
        .unwrap();
        let Value::List(rows) = r.value else { panic!() };
        let Value::Map(row) = &rows[0] else { panic!() };
        assert_eq!(row["plate"], Value::text("ABC-123"));
        assert!(matches!(&row["driver"], Value::Text(t) if t.starts_with("DRIVER_")));
        // Agents cannot write: fleet.manager is not in their scope.
        assert!(matches!(
            call(
                &d,
                &agent,
                "fleet_vehicle.create",
                Value::map([("plate", Value::text("X"))])
            ),
            Err(CallError::Forbidden(_))
        ));
    }

    #[test]
    fn agents_only_propose_installs() {
        let store = Store::new();
        let (d, _) = setup(&store);
        let agent = Principal::agent("bot", &[ADMIN_GROUP], &[ADMIN_GROUP]);
        let Err(CallError::ApprovalRequired { plan_id }) =
            call(&d, &agent, "marketplace_listing.install", by_id("fleet"))
        else {
            panic!()
        };
        assert!(!d.has_model("fleet_vehicle"));
        d.approve(&admin(), &mut Vault::new(), &plan_id).unwrap();
        assert!(d.has_model("fleet_vehicle"));
    }

    #[test]
    fn everyone_reads_settings_but_only_admins_write_them() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        let user = Principal::user("u", &["base.user"]);
        let read = |p: &Principal| call(&d, p, "setting.get", by_id("instance"));
        let v = read(&user).unwrap().value;
        assert!(matches!(v, Value::Map(m) if m["value"] == Value::text("{}")));
        let set = |p: &Principal, v: &str| {
            call(
                &d,
                p,
                "setting.update",
                Value::map([("id", Value::text("instance")), ("value", Value::text(v))]),
            )
        };
        assert!(matches!(set(&user, "{}"), Err(CallError::Forbidden(_))));
        set(&admin(), r##"{"theme":{"accent":"#6d3fd0"}}"##).unwrap();
        assert!(inst.settings().contains("#6d3fd0"));
        assert!(
            matches!(read(&user).unwrap().value, Value::Map(m) if matches!(&m["value"], Value::Text(t) if t.contains("accent")))
        );
        assert!(matches!(set(&admin(), "[1]"), Err(CallError::Handler(_))));
        assert!(matches!(
            set(&admin(), "not json"),
            Err(CallError::Handler(_))
        ));
        // An agent scoped to base.user can still read them, and cannot write.
        let bot = Principal::agent("bot", &["base.user"], &["base.user"]);
        assert!(read(&bot).is_ok());
        assert!(matches!(set(&bot, "{}"), Err(CallError::Forbidden(_))));
        // The token of a mobile app reads nothing of them (L20): not by id, not by list or search.
        let mut app = Principal::user("u", &["base.user"]);
        app.device = Some("dev_1".into());
        app.scopes = Some(["base.user".to_string()].into_iter().collect());
        assert!(matches!(read(&app), Err(CallError::Forbidden(_))));
        for id in ["setting.list", "setting.search"] {
            let r = call(&d, &app, id, Value::map([]));
            assert!(
                matches!(
                    r,
                    Err(CallError::Forbidden(_) | CallError::UnknownCommand(_))
                ),
                "{id}: {r:?}"
            );
        }
        assert!(
            !d.visible(Surface::Mcp, &app)
                .iter()
                .any(|c| c.starts_with("setting."))
        );
    }

    #[test]
    fn meta_lists_only_what_the_principal_can_see() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/fleet.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let none = Principal::user("n", &["base.user"]);
        assert!(
            d.meta(Surface::Rest, &none).iter().all(|m| m.id != "fleet"),
            "no fleet group, no fleet app"
        );
        let viewer = Principal::user("v", &["fleet.user"]);
        let fleet = d
            .meta(Surface::Rest, &viewer)
            .into_iter()
            .find(|m| m.id == "fleet")
            .unwrap();
        assert_eq!(fleet.name, "Fleet");
        let model = &fleet.models[0];
        assert_eq!(model.name, "fleet_vehicle");
        assert!(!model.can_create, "fleet.manager writes");
        assert!(model.actions.is_empty(), "dispatch needs fleet.manager too");
        let manager = Principal::user("m", &["fleet.user", "fleet.manager"]);
        let fleet = d
            .meta(Surface::Rest, &manager)
            .into_iter()
            .find(|m| m.id == "fleet")
            .unwrap();
        let model = &fleet.models[0];
        assert!(model.can_create && model.can_update);
        assert_eq!(
            model
                .actions
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            [
                "fleet_vehicle.dispatch",
                "fleet_vehicle.return_to_pool",
                "fleet_vehicle.send_to_workshop",
                "fleet_vehicle.back_in_service"
            ]
        );
        let driver = model.fields.iter().find(|f| f.name == "driver").unwrap();
        assert_eq!((driver.class, driver.personal_data), ("internal", true));
    }

    #[test]
    fn meta_keeps_the_declared_order_of_models_and_actions() {
        let store = Store::new();
        let (d, inst) = setup_with_base(&store);
        inst.install(
            include_str!("../../../../packages/projects.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let projects = d
            .meta(
                Surface::Rest,
                &Principal::user("m", &["projects.user", "projects.manager"]),
            )
            .into_iter()
            .find(|m| m.id == "projects")
            .unwrap();
        let names: Vec<&str> = projects.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            ["projects_project", "projects_milestone", "projects_task"],
            "the order of projects.toml, not the alphabet"
        );
        let actions = |model: &str| -> Vec<String> {
            projects
                .models
                .iter()
                .find(|m| m.name == model)
                .unwrap()
                .actions
                .iter()
                .map(|a| a.id.clone())
                .collect()
        };
        assert_eq!(
            actions("projects_project"),
            [
                "projects_project.start",
                "projects_project.finish",
                "projects_project.reopen"
            ]
        );
        assert_eq!(
            actions("projects_task"),
            [
                "projects_task.begin",
                "projects_task.complete",
                "projects_task.cancel",
                "projects_task.complete_now",
                "projects_task.reopen",
                "projects_task.reopen_cancelled"
            ]
        );
        // The catalogue data of D55 that the interface shows.
        assert_eq!(
            projects.summary,
            "Projects, milestones and tasks with assignees, deadlines and status flows."
        );
        assert_eq!(projects.categories, ["services", "productivity"]);
        assert_eq!(projects.maturity, "beta");
    }

    #[test]
    fn non_admins_cannot_see_or_run_module_commands() {
        let (d, _) = setup(&Store::new());
        let user = Principal::user("u", &["base.user"]);
        assert!(matches!(
            call(
                &d,
                &user,
                "module.install",
                Value::map([("manifest", Value::text("x"))])
            ),
            Err(CallError::Forbidden(_))
        ));
        assert_eq!(
            d.visible(Surface::Rest, &user),
            [
                "instance_brand.get",
                "plan.approve",
                "plan.count",
                "plan.get",
                "plan.list",
                "plan.reject",
                "setting.get"
            ],
            "only what everyone may read: the branding, the settings and the approvals inbox of D97 (which shows a person only the plans they could decide)"
        );
    }

    #[test]
    fn upload_is_validated_and_clients_cannot_spoof_the_caller() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        let bad = Value::map([("manifest", Value::text("[module]\nid = \"x\""))]);
        assert!(matches!(
            call(&d, &admin(), "module.install", bad),
            Err(CallError::Handler(_))
        ));
        let fleet = include_str!("../../../../packages/fleet.toml");
        let input = Value::map([
            ("manifest", Value::text(fleet)),
            ("_caller", Value::text("someone-else")),
        ]);
        call(&d, &admin(), "module.install", input).unwrap();
        let rec = store.backend().get(TABLE, "fleet").unwrap().unwrap();
        assert_eq!(rec["installed_by"], "root");
        assert_eq!(
            inst.list().iter().filter(|p| p.source == "upload").count(),
            1
        );
    }

    #[test]
    fn uninstall_removes_commands_but_keeps_data_and_reinstall_restores_it() {
        let store = Store::new();
        let (d, _) = setup(&store);
        let owner = Principal::user("u", &["fleet.user", "fleet.manager"]);
        call(&d, &admin(), "marketplace_listing.install", by_id("fleet")).unwrap();
        call(
            &d,
            &owner,
            "fleet_vehicle.create",
            Value::map([("plate", Value::text("KEEP-1"))]),
        )
        .unwrap();
        call(&d, &admin(), "module.uninstall", by_id("fleet")).unwrap();
        assert!(!d.has_model("fleet_vehicle"));
        assert!(matches!(
            call(
                &d,
                &owner,
                "fleet_vehicle.list",
                Value::Map(Default::default())
            ),
            Err(CallError::UnknownCommand(_))
        ));
        call(&d, &admin(), "marketplace_listing.install", by_id("fleet")).unwrap();
        let r = call(
            &d,
            &owner,
            "fleet_vehicle.list",
            Value::Map(Default::default()),
        )
        .unwrap();
        let Value::List(rows) = r.value else { panic!() };
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn collisions_builtins_and_downgrades_are_refused() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        let fleet = include_str!("../../../../packages/fleet.toml");
        assert!(
            inst.install(
                &fleet
                    .replace("id = \"fleet\"", "id = \"platform\"")
                    .replace("fleet_vehicle", "platform_vehicle"),
                "upload",
                "r"
            )
            .unwrap_err()
            .contains("built-in")
        );
        inst.install(fleet, "upload", "r").unwrap();
        assert!(
            inst.install(fleet, "upload", "r")
                .unwrap_err()
                .contains("already installed")
        );
        let newer = fleet_at("0.9.0");
        assert_eq!(
            inst.install(&newer, "upload", "r").unwrap().version,
            "0.9.0"
        );
        assert!(
            inst.install(fleet, "upload", "r")
                .unwrap_err()
                .contains("would be a downgrade")
        );
        assert!(d.has_model("fleet_vehicle"));
        let needs = fleet
            .replace("id = \"fleet\"", "id = \"other\"")
            .replace("fleet_vehicle", "other_vehicle")
            .replacen(
                "[[model]]",
                "[module.dependencies]\nghost = \"^0.1\"\n\n[[model]]",
                1,
            );
        assert!(
            inst.install(&needs, "upload", "r")
                .unwrap_err()
                .contains("ghost ^0.1")
        );
    }

    #[test]
    fn packages_survive_a_restart() {
        let store = Store::new();
        let (_first, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/helpdesk.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let (d2, inst2) = setup(&store);
        assert!(!d2.has_model("helpdesk_ticket"));
        assert!(inst2.load_installed().is_empty());
        assert!(d2.has_model("helpdesk_ticket"));
    }

    /// The model `device` is the built-in model of the devices of mobile apps (the D64 amendment).
    /// A package that declares it cannot be installed, and one that was installed before the name
    /// was taken is not loaded at start: its rows are in the table the devices are in, and they
    /// must not be read, renamed or ended as the devices of people. Nothing of it is deleted. (A
    /// package names its models after its id, so only a package called `device` can have one.)
    #[test]
    fn a_package_with_a_model_called_device_is_refused_and_one_installed_before_is_not_loaded() {
        let package = r#"
[module]
id = "device"
version = "0.1.0"
name = "Gadget"
description = "Gadgets"
requires_core = "^0.2"

[[model]]
name = "device"
description = "A gadget"
read_group = "gadget.user"
write_group = "gadget.manager"

  [[model.field]]
  name = "label"
  description = "What it is called"
  class = "none"
"#;
        let store = Store::new();
        let (d, inst) = setup(&store);
        let e = inst.install(package, "upload", "root").unwrap_err();
        assert!(e.contains("`device`"), "{e}");
        assert!(!d.has_model("device"), "{}", d.has_model("device"));
        // An instance that has had it since before: the stored record, as the installer writes it.
        let record: Fields = [
            ("manifest".to_string(), J::from(package)),
            ("version".to_string(), J::from("0.1.0")),
            ("source".to_string(), J::from("upload")),
            ("installed_by".to_string(), J::from("root")),
            ("installed_at".to_string(), J::from(1_700_000_000_u64)),
        ]
        .into_iter()
        .collect();
        store.backend().insert(TABLE, "device", &record).unwrap();
        let (d2, inst2) = setup(&store);
        let failed = inst2.load_installed();
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(failed[0].0, "device");
        assert!(
            failed[0].1.contains("`device`") && failed[0].1.contains("records are untouched"),
            "{}",
            failed[0].1
        );
        assert!(!d2.has_model("device"), "no command of it exists");
        // The package and its rows are still there.
        assert!(store.backend().get(TABLE, "device").unwrap().is_some());
    }

    fn device_package(version: &str) -> String {
        format!(
            r#"
[module]
id = "device"
version = "{version}"
name = "Gadget"
description = "Gadgets"
requires_core = "^0.2"

[[model]]
name = "device"
description = "A gadget"
read_group = "gadget.user"
write_group = "gadget.manager"

  [[model.field]]
  name = "label"
  description = "What it is called"
  class = "none"
"#
        )
    }

    /// The stored record of a package called `device`, as the installer writes it (with the
    /// earlier version a rollback goes back to, when given).
    fn stored_device_package(version: &str, previous: Option<&str>) -> Fields {
        let mut f: Fields = [
            ("manifest".to_string(), J::from(device_package(version))),
            ("version".to_string(), J::from(version)),
            ("source".to_string(), J::from("upload")),
            ("installed_by".to_string(), J::from("root")),
            ("installed_at".to_string(), J::from(1_700_000_000_u64)),
        ]
        .into_iter()
        .collect();
        if let Some(p) = previous {
            f.insert("previous_manifest".into(), J::from(device_package(p)));
            f.insert("previous_version".into(), J::from(p));
            f.insert("previous_source".into(), J::from("upload"));
        }
        f
    }

    /// The refusal is in the one place every route registers a package: a rollback to a version
    /// that has a model called `device`, and another process that stored such a package, do not
    /// give the package commands over the table the devices of people are in (a fault of
    /// `load_installed` alone, found by the second review of the mobile sign-in).
    #[test]
    fn a_rollback_and_a_sync_do_not_register_a_package_with_a_model_called_device() {
        // Rollback: version 0.2.0 is stored, 0.1.0 is the earlier one, both have the model.
        let store = Store::new();
        store
            .backend()
            .insert(
                TABLE,
                "device",
                &stored_device_package("0.2.0", Some("0.1.0")),
            )
            .unwrap();
        let (d, inst) = setup(&store);
        assert_eq!(inst.load_installed().len(), 1, "not registered at start");
        assert!(!d.has_model("device"));
        let e = inst.rollback("device", "root").unwrap_err();
        assert!(
            e.contains("`device`") && e.contains("not registered"),
            "{e}"
        );
        assert!(!d.has_model("device"), "nothing of it was registered");
        let after = store.backend().get(TABLE, "device").unwrap().unwrap();
        assert_eq!(after["version"], "0.2.0", "and the record was not changed");
        assert!(after.contains_key("previous_manifest"));

        // Sync: another process stores the package after this one started.
        let store = Store::new();
        let (d, inst) = setup(&store);
        assert!(inst.load_installed().is_empty());
        store
            .backend()
            .insert(TABLE, "device", &stored_device_package("0.1.0", None))
            .unwrap();
        store
            .backend()
            .counter_add("modules.version", 0, false)
            .unwrap();
        inst.last_check_ms
            .store(0, std::sync::atomic::Ordering::Release);
        inst.sync_modules();
        assert!(!d.has_model("device"), "the sync did not register it");
        // And not when it is upgraded elsewhere either (the fingerprint moves).
        let mut newer = stored_device_package("0.2.0", Some("0.1.0"));
        newer.insert("installed_at".into(), J::from(1_700_000_100_u64));
        store.backend().update(TABLE, "device", &newer).unwrap();
        store
            .backend()
            .counter_add("modules.version", 0, false)
            .unwrap();
        inst.last_check_ms
            .store(0, std::sync::atomic::Ordering::Release);
        inst.sync_modules();
        assert!(!d.has_model("device"));
    }

    /// The stored record of a package, as the installer writes it.
    fn stored_package(manifest: &str, version: &str) -> Fields {
        [
            ("manifest".to_string(), J::from(manifest)),
            ("version".to_string(), J::from(version)),
            ("source".to_string(), J::from("upload")),
            ("installed_by".to_string(), J::from("root")),
            ("installed_at".to_string(), J::from(1_700_000_000_u64)),
        ]
        .into_iter()
        .collect()
    }

    /// A package of one model; `needs` is its dependencies and `points` the target of a reference.
    fn small_package(id: &str, model: &str, needs: &str, points: Option<&str>) -> String {
        let field = points.map_or(String::new(), |to| {
            format!(
                "
  [[model.field]]
  name = \"about\"
  description = \"What it is about\"
  class = \"none\"
  kind = \"ref\"
  to = \"{to}\"
"
            )
        });
        format!(
            "[module]
id = \"{id}\"
version = \"0.1.0\"
name = \"{id}\"
description = \"d\"
requires_core = \"^0.2\"

[module.dependencies]
{needs}

[[model]]
name = \"{model}\"
description = \"m\"
read_group = \"{id}.user\"
write_group = \"{id}.user\"

  [[model.field]]
  name = \"title\"
  description = \"t\"
  class = \"none\"
{field}"
        )
    }

    /// An installer whose program has a module called `ai` with the model `ai_session` (what 0.2.4
    /// brought), over a store that holds `packages`.
    fn after_the_name_was_taken(
        store: &Store,
        packages: &[(&str, String)],
    ) -> (Arc<Dispatcher>, Arc<Installer>) {
        for (id, text) in packages {
            store
                .backend()
                .insert(TABLE, id, &stored_package(text, "0.1.0"))
                .unwrap();
        }
        let d = Arc::new(Dispatcher::new());
        let ai = Module {
            id: "ai".into(),
            name: "AI assistant".into(),
            meta: ModuleMeta {
                version: "0.2.4".into(),
                ..Default::default()
            },
            models: vec![ModelDef {
                name: "ai_session",
                description: "A chat",
                read_group: "*",
                write_group: "*",
                access: None,
                fields: vec![],
                commands: vec![],
                ext: Default::default(),
            }],
            ..Default::default()
        };
        let inst = Installer::new(
            store.clone(),
            &d,
            vec![admin_module(), ai],
            Arc::new(Bundled),
        );
        register_admin(&d, &inst);
        (d, inst)
    }

    /// Z42: an update brings a built-in module whose id a package of the instance has (0.2.4
    /// brought `ai`). The package is not loaded, its record and rows stay, and the reason says
    /// what to do: another id, on the version that still loads it.
    #[test]
    fn a_package_whose_id_a_new_version_took_is_not_loaded_and_is_told_the_way_out() {
        let store = Store::new();
        let (d, inst) = after_the_name_was_taken(
            &store,
            &[("ai", small_package("ai", "ai_animal", "", None))],
        );
        let failed = inst.load_installed();
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(!d.has_model("ai_animal"), "nothing of it is registered");
        let why = &failed[0].1;
        for part in [
            "the id of a built-in module of this version",
            "records are untouched",
            "go back to the version of obop that still loads it",
            "under another id",
            "copy its records",
            "docs/DEPLOY.md, \"When a new version takes a name of yours\"",
        ] {
            assert!(why.contains(part), "{part:?} is missing: {why}");
        }
        assert_eq!(not_loaded_rows(&d)[0]["reason"], J::from(why.as_str()));
        // With its records copied, the leftover goes and the built-in module stays.
        inst.uninstall("ai").unwrap();
        assert!(not_loaded_rows(&d).is_empty());
        assert!(inst.uninstall("ai").unwrap_err().contains("built-in"));
    }

    /// Z42: a package that needs one which this version does not load is held back too, whether the
    /// dependency lost its id or the name of a model, at any depth, and in any order of the store.
    /// Loaded, it would point at the built-in module that has the name now.
    #[test]
    fn a_package_that_needs_one_that_is_not_loaded_is_held_back_and_says_why() {
        let packages = [
            // Stored before what it needs, as after an update that added the dependency.
            (
                "vet",
                small_package("vet", "vet_bill", "stable = \"^0.1\"", None),
            ),
            ("ai", small_package("ai", "ai_animal", "", None)),
            (
                "stable",
                small_package("stable", "stable_box", "ai = \"^0.1\"", Some("ai_animal")),
            ),
            // Any version would do, but it points at a model of the package.
            (
                "feed",
                small_package("feed", "feed_plan", "ai = \">=0.1\"", Some("ai_animal")),
            ),
            (
                "ai_session",
                small_package("ai_session", "ai_session", "", None),
            ),
            (
                "notes",
                small_package("notes", "notes_page", "ai_session = \"*\"", None),
            ),
            // It means the built-in module, and it has nothing to do with the leftover.
            (
                "helper",
                small_package("helper", "helper_rule", "ai = \"^0.2\"", None),
            ),
        ];
        let store = Store::new();
        let (d, inst) = after_the_name_was_taken(&store, &packages);
        let failed: BTreeMap<String, String> = inst.load_installed().into_iter().collect();
        assert_eq!(
            failed.keys().map(String::as_str).collect::<Vec<_>>(),
            ["ai", "ai_session", "feed", "notes", "stable", "vet"],
            "{failed:?}"
        );
        assert!(d.has_model("helper_rule"));
        for m in ["stable_box", "feed_plan", "notes_page", "vet_bill"] {
            assert!(!d.has_model(m), "{m} is loaded");
        }
        assert!(
            failed["stable"].contains("it needs the package ai, which is not loaded: a built-in module of this version of obop has the id `ai`"),
            "{failed:?}"
        );
        assert!(
            failed["feed"].contains("needs the package ai,"),
            "{failed:?}"
        );
        assert!(
            failed["notes"].contains("needs the package ai_session, which is not loaded: this version of obop has taken the name of its model `ai_session`"),
            "{failed:?}"
        );
        assert!(
            failed["vet"].contains(
                "needs the package stable, which is not loaded: it needs the package ai,"
            ),
            "{failed:?}"
        );
        assert_eq!(not_loaded_rows(&d).len(), 6);

        // The leftover cannot be pulled away from under them: they would load against the
        // built-in module at the next start.
        let e = inst.uninstall("ai").unwrap_err();
        assert!(
            e.contains("ai is required by") && e.contains("stable"),
            "{e}"
        );
        assert!(!e.contains("helper"), "{e}");
        for id in ["vet", "stable", "feed"] {
            inst.uninstall(id).unwrap();
        }
        inst.uninstall("ai").unwrap();
        assert!(
            d.has_model("helper_rule"),
            "the one that means the module stays"
        );
        assert_eq!(not_loaded_rows(&d).len(), 2);
    }

    fn not_loaded_rows(d: &Dispatcher) -> Vec<serde_json::Value> {
        let r = call(d, &admin(), "module.not_loaded", Value::map([])).unwrap();
        r.value.to_json()["not_loaded"].as_array().unwrap().clone()
    }

    /// `module.not_loaded` is what is stored and not registered, whatever the cause: here a
    /// stored package whose model the platform now has (found at start), the same record stored
    /// by another process after the start (found by the call itself, no sync by hand), and
    /// nothing once the record is gone. Admin only, and the answer is no list for anyone else.
    #[test]
    fn not_loaded_names_every_stored_package_that_is_not_registered_and_only_to_an_admin() {
        // Healthy: nothing stored, and a package that installed.
        let store = Store::new();
        let (d, inst) = setup(&store);
        assert!(inst.load_installed().is_empty());
        assert!(not_loaded_rows(&d).is_empty(), "nothing installed");
        inst.install(
            "[module]
id = \"fine\"
version = \"0.1.0\"
name = \"Fine\"
description = \"d\"
requires_core = \"^0.2\"

[[model]]
name = \"fine_item\"
description = \"i\"
read_group = \"fine.user\"
write_group = \"fine.user\"

  [[model.field]]
  name = \"title\"
  description = \"t\"
  class = \"none\"
",
            "upload",
            "root",
        )
        .unwrap();
        assert!(not_loaded_rows(&d).is_empty(), "everything is loaded");

        // Found at start.
        let store = Store::new();
        store
            .backend()
            .insert(TABLE, "device", &stored_device_package("0.1.0", None))
            .unwrap();
        let (d, inst) = setup(&store);
        assert_eq!(inst.load_installed().len(), 1);
        let rows = not_loaded_rows(&d);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["id"], "device");
        assert_eq!(rows[0]["version"], "0.1.0");
        assert!(!rows[0]["name"].as_str().unwrap().is_empty());
        assert!(
            rows[0]["reason"].as_str().unwrap().contains("`device`"),
            "{rows:?}"
        );

        // Refused to a person without the administrator group, and to an agent without it.
        for p in [
            Principal::user("sam", &["base.user"]),
            Principal::agent("bot", &["base.user"], &["base.user"]),
        ] {
            let e = call(&d, &p, "module.not_loaded", Value::map([])).unwrap_err();
            assert!(matches!(e, CallError::Forbidden(_)), "{e:?}");
        }

        // Gone with the record.
        inst.uninstall("device").unwrap();
        assert!(not_loaded_rows(&d).is_empty());

        // Found by a sync: stored by another process after this one started. The call looks for
        // itself; nothing here calls `sync_modules`.
        let store = Store::new();
        let (d, inst) = setup(&store);
        assert!(inst.load_installed().is_empty());
        assert!(not_loaded_rows(&d).is_empty());
        store
            .backend()
            .insert(TABLE, "device", &stored_device_package("0.1.0", None))
            .unwrap();
        store
            .backend()
            .counter_add("modules.version", 0, false)
            .unwrap();
        let rows = not_loaded_rows(&d);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(
            rows[0]["reason"].as_str().unwrap().contains("`device`"),
            "the reason of the sync is kept: {rows:?}"
        );

        // A stored record this process never tried to register (no counter moved) is still
        // listed, and says that it noted no reason.
        let store = Store::new();
        let (d, inst) = setup(&store);
        assert!(inst.load_installed().is_empty());
        store
            .backend()
            .insert(TABLE, "device", &stored_device_package("0.1.0", None))
            .unwrap();
        let rows = not_loaded_rows(&d);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["reason"], NO_REASON);
    }

    /// A package that declares a name the platform reserves later (D75): installing it is
    /// refused, but one that was installed before is registered again at start and keeps its
    /// field, until an upgrade has to rename it.
    #[test]
    fn a_package_installed_before_a_name_was_reserved_still_loads_and_its_upgrade_is_refused() {
        for (old_name, new_name) in [("created_at", "recorded_at"), ("row_version", "revision")] {
            exercise_legacy_rename(old_name, new_name);
        }
    }

    fn exercise_legacy_rename(old_name: &str, new_name: &str) {
        let package = |version: &str, field: &str| {
            format!(
                r#"
[module]
id = "gadget"
version = "{version}"
name = "Gadget"
description = "Gadgets"
requires_core = "^0.2"

[[model]]
name = "gadget_item"
description = "A gadget"
read_group = "gadget.user"
write_group = "gadget.manager"

  [[model.field]]
  name = "{field}"
  description = "When the gadget was made"
  class = "none"
"#
            )
        };
        let store = Store::new();
        let (d, inst) = setup(&store);
        // Installing it today is refused, and says what to use instead.
        let e = inst
            .install(&package("0.1.0", "created_at"), "upload", "root")
            .unwrap_err();
        assert!(
            e.contains("`created_at`") && e.contains("`recorded_at`"),
            "{e}"
        );
        assert!(!d.has_model("gadget_item"));
        // An instance that has had it since before: the stored record, as the installer writes it.
        let old = package("0.1.0", old_name);
        let record: Fields = [
            ("manifest".to_string(), J::from(old.as_str())),
            ("version".to_string(), J::from("0.1.0")),
            ("source".to_string(), J::from("upload")),
            ("installed_by".to_string(), J::from("root")),
            ("installed_at".to_string(), J::from(1_700_000_000_u64)),
        ]
        .into_iter()
        .collect();
        store.backend().insert(TABLE, "gadget", &record).unwrap();
        let (d2, inst2) = setup(&store);
        assert!(inst2.load_installed().is_empty(), "it is registered again");
        assert!(d2.has_model("gadget_item"));
        // The Modules page still lists what it contains.
        let listed = inst2.list();
        let mine = listed.iter().find(|p| p.id == "gadget").unwrap();
        assert_eq!(mine.module.models.len(), 1, "the contents are not emptied");
        // The data it belongs to is writable with its own field: the name is not read-only there.
        assert!(
            !mine.module.models[0].is_system_field(old_name),
            "an installed package's own field stays its own"
        );
        // An upgrade that keeps the name is refused; renaming it lets the upgrade through.
        let e = inst2
            .install(&package("0.1.1", old_name), "upload", "root")
            .unwrap_err();
        assert!(e.contains(old_name), "{e}");
        let db = store.backend();
        db.insert(
            "gadget_item",
            "one",
            &[(old_name.to_owned(), J::from("legacy"))]
                .into_iter()
                .collect(),
        )
        .unwrap();
        let upgrade = package("0.1.1", new_name);
        let advice = inst2.install(&upgrade, "upload", "root").unwrap_err();
        let (_, step) = advice.split_once("[[migration]]").expect(&advice);
        let preview = inst2
            .preview(Request::Manifest(&upgrade))
            .unwrap()
            .to_json();
        assert_eq!(
            preview["steps"][0]["suggested_migrations"][0],
            format!("[[migration]]{step}")
        );
        let renamed = inst2
            .install(&format!("{upgrade}\n[[migration]]{step}"), "upload", "root")
            .unwrap();
        assert_eq!(renamed.version, "0.1.1");
        assert_eq!(
            db.get("gadget_item", "one").unwrap().unwrap()[new_name],
            "legacy"
        );
        assert!(d2.only_reads("gadget_item.history"));
        let history = db
            .history(&obop_storage::HistoryQuery::of("gadget_item", "one", 1))
            .unwrap();
        assert_eq!(history[0].actor, "root");
        assert_eq!(history[0].via["path"], "migration");
        inst2.rollback("gadget", "root").unwrap();
        assert_eq!(
            db.get("gadget_item", "one").unwrap().unwrap()[old_name],
            "legacy"
        );
    }

    /// `history` became a generated command name (D75). A package that was installed with an
    /// action of that name loads at start with its data reachable, shows the action, installing
    /// or upgrading to a version that keeps the name is refused with the name to use, and rolling
    /// back to the version that has it works.
    #[test]
    fn a_package_installed_with_an_action_called_history_keeps_working_until_it_is_renamed() {
        let package = |version: &str, action: &str| {
            format!(
                r#"
[module]
id = "gadget"
version = "{version}"
name = "Gadget"
description = "Gadgets"
requires_core = "^0.2"

[[model]]
name = "gadget_item"
description = "A gadget"
read_group = "gadget.user"
write_group = "gadget.manager"

  [[model.field]]
  name = "title"
  description = "What it is"
  class = "none"

  [[model.field]]
  name = "state"
  description = "new or done"
  class = "none"
  kind = "select"
  options = ["new", "done"]

  [[model.action]]
  name = "{action}"
  description = "Mark the gadget done"
  field = "state"
  from = "new"
  to = "done"
"#
            )
        };
        let mgr = Principal::user("mgr", &["gadget.manager", "gadget.user"]);
        let old = package("0.1.0", "history");
        // A fresh install of it is refused, and says what to call the action.
        let (_d0, inst0) = setup(&Store::new());
        let e = inst0.install(&old, "upload", "root").unwrap_err();
        assert!(e.contains("bad action name \"history\""), "{e}");
        assert!(e.contains("`show_history`"), "{e}");
        // An instance that has had it since before: the stored record, as the installer writes it.
        let record: Fields = [
            ("manifest".to_string(), J::from(old.as_str())),
            ("version".to_string(), J::from("0.1.0")),
            ("source".to_string(), J::from("upload")),
            ("installed_by".to_string(), J::from("root")),
            ("installed_at".to_string(), J::from(1_700_000_000_u64)),
        ]
        .into_iter()
        .collect();
        let store = Store::new();
        store.backend().insert(TABLE, "gadget", &record).unwrap();
        let (d, inst) = setup(&store);
        assert!(inst.load_installed().is_empty(), "it is registered again");
        assert!(d.has_model("gadget_item"));
        // The list, the dependency view and the summary all still know the package.
        assert!(inst.list().iter().any(|p| p.id == "gadget"));
        assert!(inst.installed_manifests().contains_key("gadget"));
        // Its data is reachable, and the action is an action: it is on the surface and it works.
        let made = call(
            &d,
            &mgr,
            "gadget_item.create",
            Value::map([("title", Value::text("lamp"))]),
        )
        .unwrap();
        let id = id_of(&made);
        let info = d.meta(Surface::Rest, &mgr);
        let model = info
            .iter()
            .flat_map(|m| m.models.iter())
            .find(|m| m.name == "gadget_item")
            .expect("the model is in the metadata");
        assert!(
            model.actions.iter().any(|a| a.id == "gadget_item.history"),
            "{:?}",
            model.actions.iter().map(|a| &a.id).collect::<Vec<_>>()
        );
        let moved = call(&d, &mgr, "gadget_item.history", by_id(&id)).unwrap();
        match &moved.value {
            Value::Map(m) => assert_eq!(m["state"], Value::text("done")),
            other => panic!("{other:?}"),
        }
        let listed = call(&d, &mgr, "gadget_item.list", Value::map([])).unwrap();
        match &listed.value {
            Value::List(rows) => assert_eq!(rows.len(), 1),
            other => panic!("{other:?}"),
        }
        // An upgrade that keeps the name is refused, with the name to use; renaming lets it
        // through; and the way back to the version that has the action works.
        let e = inst
            .install(&package("0.1.1", "history"), "upload", "root")
            .unwrap_err();
        assert!(e.contains("`show_history`"), "{e}");
        assert_eq!(version_of_package(&inst, "gadget"), "0.1.0");
        let up = inst
            .install(&package("0.1.1", "show_history"), "upload", "root")
            .unwrap();
        assert_eq!(up.version, "0.1.1");
        assert!(d.has_model("gadget_item"));
        let back = call(&d, &admin(), "module.rollback", by_id("gadget")).unwrap();
        match &back.value {
            Value::Map(m) => assert_eq!(m["version"], Value::text("0.1.0")),
            other => panic!("{other:?}"),
        }
        assert_eq!(version_of_package(&inst, "gadget"), "0.1.0");
        let again = call(
            &d,
            &mgr,
            "gadget_item.create",
            Value::map([("title", Value::text("b"))]),
        )
        .unwrap();
        let moved = call(&d, &mgr, "gadget_item.history", by_id(&id_of(&again))).unwrap();
        match &moved.value {
            Value::Map(m) => assert_eq!(m["state"], Value::text("done")),
            other => panic!("{other:?}"),
        }
        // And a restart after the rollback still loads it.
        let (d3, inst3) = setup(&store);
        assert!(inst3.load_installed().is_empty());
        assert!(d3.has_model("gadget_item"));
    }

    fn version_of_package(inst: &Installer, id: &str) -> String {
        inst.list()
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.version)
            .unwrap_or_default()
    }

    #[test]
    fn approval_flagged_actions_make_agents_propose() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/helpdesk.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        // `create` only starts a ticket in its first state (D48), so put one in `resolved`
        // the way an import would: straight into the store.
        let id = store
            .insert(
                "helpdesk_ticket",
                [
                    ("subject".to_string(), Value::text("printer")),
                    ("state".to_string(), Value::text("resolved")),
                ]
                .into(),
            )
            .unwrap();
        let bot = Principal::agent("bot", &["helpdesk.manager"], &["helpdesk.manager"]);
        assert!(matches!(
            call(&d, &bot, "helpdesk_ticket.close", by_id(&id)),
            Err(CallError::ApprovalRequired { .. })
        ));
    }

    #[test]
    fn installed_models_validate_field_kinds_and_actions_keep_working() {
        let store = Store::new();
        let (d, _) = setup_with_base(&store);
        call(
            &d,
            &admin(),
            "marketplace_listing.install",
            by_id("projects"),
        )
        .unwrap();
        let u = Principal::user("u", &["projects.user", "projects.manager"]);
        let msg = |r: Result<obop_commands::Response, CallError>| match r {
            Err(CallError::Handler(m)) => m,
            other => panic!("expected a handler error, got {other:?}"),
        };
        // A required field, a select outside its options and a dangling ref are all refused.
        let task = |extra: Vec<(&str, Value)>| {
            let mut v = vec![("title", Value::text("Write docs"))];
            v.extend(extra);
            Value::Map(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect())
        };
        assert!(
            msg(call(
                &d,
                &u,
                "projects_task.create",
                Value::map([("assignee", Value::text("x"))])
            ))
            .contains("projects_task.title is required")
        );
        assert!(
            msg(call(
                &d,
                &u,
                "projects_task.create",
                task(vec![("state", Value::text("blocked"))])
            ))
            .contains("one of: todo, doing, done")
        );
        assert!(
            msg(call(
                &d,
                &u,
                "projects_task.create",
                task(vec![("project_id", Value::text("ghost"))])
            ))
            .contains("there is no projects_project ghost")
        );
        let p = call(
            &d,
            &u,
            "projects_project.create",
            Value::map([
                ("name", Value::text("Site")),
                ("state", Value::text("planned")),
            ]),
        )
        .unwrap();
        let t = call(
            &d,
            &u,
            "projects_task.create",
            task(vec![
                ("project_id", Value::text(&id_of(&p))),
                ("state", Value::text("todo")),
            ]),
        )
        .unwrap();
        // The transition action still works and lands on an allowed option.
        call(&d, &u, "projects_task.begin", by_id(&id_of(&t))).unwrap();
        assert_eq!(
            store.field("projects_task", &id_of(&t), "state"),
            Some(Value::text("doing"))
        );
    }

    fn handler_error(r: Result<obop_commands::Response, CallError>) -> String {
        match r {
            Err(CallError::Handler(m)) => m,
            other => panic!("expected a handler error, got {other:?}"),
        }
    }

    #[test]
    fn installed_packages_govern_their_state_fields() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/helpdesk.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let agent = Principal::user("a", &["helpdesk.agent"]);
        let manager = Principal::user("m", &["helpdesk.agent", "helpdesk.manager"]);
        let bot = Principal::agent(
            "bot",
            &["helpdesk.agent", "helpdesk.manager"],
            &["helpdesk.agent", "helpdesk.manager"],
        );
        // The state is required, yet may be left out: it defaults to the first option.
        let id = id_of(
            &call(
                &d,
                &agent,
                "helpdesk_ticket.create",
                Value::map([("subject", Value::text("printer"))]),
            )
            .unwrap(),
        );
        assert_eq!(
            store.field("helpdesk_ticket", &id, "state"),
            Some(Value::text("open"))
        );
        let e = handler_error(call(
            &d,
            &agent,
            "helpdesk_ticket.create",
            Value::map([
                ("subject", Value::text("x")),
                ("state", Value::text("closed")),
            ]),
        ));
        assert!(e.contains("starts as \"open\""), "{e}");
        let set = |p: &Principal, st: &str| {
            call(
                &d,
                p,
                "helpdesk_ticket.update",
                Value::Map(
                    [
                        ("id".to_string(), Value::text(&id)),
                        ("state".to_string(), Value::text(st)),
                    ]
                    .into(),
                ),
            )
        };
        // open -> closed skips two steps; the message names where it can go.
        let e = handler_error(set(&agent, "closed"));
        assert!(e.contains("it can only go to: in_progress"), "{e}");
        set(&agent, "in_progress").unwrap();
        // Resolving needs the resolution (D95 `needs`): without it the move is refused.
        let e = handler_error(set(&agent, "resolved"));
        assert!(e.contains("needs resolution"), "{e}");
        call(
            &d,
            &agent,
            "helpdesk_ticket.update",
            Value::map([
                ("id", Value::text(&id)),
                ("resolution", Value::text("new toner")),
            ]),
        )
        .unwrap();
        set(&agent, "resolved").unwrap();
        // Closing needs helpdesk.manager and, for an agent, an approval.
        let e = handler_error(set(&agent, "closed"));
        assert!(
            e.contains("close action") && e.contains("helpdesk.manager"),
            "{e}"
        );
        let Err(CallError::ApprovalRequired { plan_id }) = set(&bot, "closed") else {
            panic!("an agent only proposes the implicit close")
        };
        assert_eq!(
            store.field("helpdesk_ticket", &id, "state"),
            Some(Value::text("resolved"))
        );
        d.approve(&manager, &mut Vault::new(), &plan_id).unwrap();
        assert_eq!(
            store.field("helpdesk_ticket", &id, "state"),
            Some(Value::text("closed"))
        );
        // No update leaves a final state either.
        let e = handler_error(set(&manager, "open"));
        assert!(e.contains("no transition leaves \"closed\""), "{e}");
    }

    #[test]
    fn an_action_refuses_a_record_with_an_empty_required_field() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/helpdesk.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let agent = Principal::user("a", &["helpdesk.agent"]);
        // A record imported without its required subject.
        let id = store
            .insert(
                "helpdesk_ticket",
                [("state".to_string(), Value::text("open"))].into(),
            )
            .unwrap();
        let e = handler_error(call(&d, &agent, "helpdesk_ticket.take", by_id(&id)));
        assert!(e.contains("helpdesk_ticket.subject is required"), "{e}");
        assert_eq!(
            store.field("helpdesk_ticket", &id, "state"),
            Some(Value::text("open"))
        );
        call(
            &d,
            &agent,
            "helpdesk_ticket.update",
            Value::map([("id", Value::text(&id)), ("subject", Value::text("fixed"))]),
        )
        .unwrap();
        call(&d, &agent, "helpdesk_ticket.take", by_id(&id)).unwrap();
    }

    #[test]
    fn installed_models_get_delete_and_search_and_the_ref_rule() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/helpdesk.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let manager = Principal::user("m", &["helpdesk.agent", "helpdesk.manager"]);
        let sla = id_of(
            &call(
                &d,
                &manager,
                "helpdesk_sla.create",
                Value::map([
                    ("name", Value::text("Gold")),
                    ("priority", Value::text("high")),
                    ("first_response_minutes", Value::Int(10)),
                    ("resolution_minutes", Value::Int(60)),
                ]),
            )
            .unwrap(),
        );
        let ticket = id_of(
            &call(
                &d,
                &manager,
                "helpdesk_ticket.create",
                Value::map([
                    ("subject", Value::text("t1")),
                    ("sla_id", Value::text(&sla)),
                ]),
            )
            .unwrap(),
        );
        let e = handler_error(call(&d, &manager, "helpdesk_sla.delete", by_id(&sla)));
        assert!(
            e.contains("helpdesk_ticket (1)") && e.contains(&ticket),
            "{e}"
        );
        // The agent must first be able to see the ticket. Even after assignment
        // it can only propose the delete.
        let bot = Principal::agent("b", &["helpdesk.agent"], &["helpdesk.agent"]);
        let e = handler_error(call(&d, &bot, "helpdesk_ticket.delete", by_id(&ticket)));
        assert!(e.contains("record_not_found"), "{e}");
        call(
            &d,
            &manager,
            "helpdesk_ticket.update",
            Value::map([("id", Value::text(&ticket)), ("assignee", Value::text("b"))]),
        )
        .unwrap();
        assert!(matches!(
            call(&d, &bot, "helpdesk_ticket.delete", by_id(&ticket)),
            Err(CallError::ApprovalRequired { .. })
        ));
        call(&d, &manager, "helpdesk_ticket.delete", by_id(&ticket)).unwrap();
        call(&d, &manager, "helpdesk_sla.delete", by_id(&sla)).unwrap();
        let r = call(
            &d,
            &manager,
            "helpdesk_ticket.search",
            Value::map([("limit", Value::Int(10))]),
        )
        .unwrap();
        assert_eq!(
            r.value,
            Value::map([("rows", Value::List(vec![])), ("total", Value::Int(0))])
        );
    }

    #[test]
    fn refs_to_models_outside_the_package_need_them_installed() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        let pkg = r#"
[module]
id = "notes"
version = "0.1.0"
name = "Notes"
description = "Notes about customers"
requires_core = "^0.2"

[[model]]
name = "notes_note"
description = "A note"
read_group = "notes.user"
write_group = "notes.user"

  [[model.field]]
  name = "party_id"
  description = "Who the note is about"
  class = "none"
  kind = "ref"
  to = "party"
"#;
        let e = inst.install(pkg, "upload", "root").unwrap_err();
        assert!(
            e.contains("refers to model party, which no dependency of notes provides"),
            "{e}"
        );
        // Once a model of that name is registered, the same package installs.
        let party = Module {
            id: "base".into(),
            name: "Contacts".into(),
            models: vec![ModelDef {
                name: "party",
                description: "p",
                read_group: "base.user",
                write_group: "base.user",
                access: None,
                fields: vec![],
                commands: vec![],
                ext: Default::default(),
            }],
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: Default::default(),
        };
        d.register_crud(&party, &store);
        inst.install(pkg, "upload", "root").unwrap();
    }

    /// Fleet with a few German and Finnish labels (a partial translation on purpose).
    const FLEET_LABELS: &str = r#"
[labels.de.module]
name = "Fuhrpark"
description = "Fahrzeuge und Fahrer"

[labels.de.model.fleet_vehicle]
name = "Fahrzeug"
description = "Ein Fahrzeug des Unternehmens"

[labels.de.model.fleet_vehicle.field.plate]
label = "Kennzeichen"
description = "Amtliches Kennzeichen"

[labels.de.model.fleet_vehicle.field.state]
label = "Verfügbarkeit"

[labels.de.model.fleet_vehicle.field.state.options]
available = "Verfügbar"
in_service = "Im Einsatz"

[labels.de.model.fleet_vehicle.action.dispatch]
label = "In Betrieb nehmen"
description = "Ein verfügbares Fahrzeug in Betrieb nehmen"

[labels.fi.module]
name = "Autokanta"

[labels.fi.model.fleet_vehicle.action.dispatch]
label = "Ota käyttöön"
"#;

    /// The bundled fleet package under another version, whatever its own is.
    fn fleet_at(version: &str) -> String {
        let fleet = include_str!("../../../../packages/fleet.toml");
        let own = fleet.lines().find(|l| l.starts_with("version = ")).unwrap();
        fleet.replacen(own, &format!("version = \"{version}\""), 1)
    }

    fn fleet_with_labels(version: &str, labels: &str) -> String {
        Manifest::combine(&fleet_at(version), labels)
    }

    fn fleet_meta(d: &Dispatcher) -> obop_commands::ModuleInfo {
        let manager = Principal::user("m", &["fleet.user", "fleet.manager"]);
        d.meta(Surface::Rest, &manager)
            .into_iter()
            .find(|m| m.id == "fleet")
            .unwrap()
    }

    #[test]
    fn meta_carries_labels_only_where_translated() {
        let (d, inst) = setup(&Store::new());
        inst.install(
            include_str!("../../../../packages/fleet.toml"),
            "upload",
            "root",
        )
        .unwrap();
        let plain = fleet_meta(&d);
        assert!(plain.labels.is_empty() && plain.descriptions.is_empty());
        assert!(plain.models.iter().all(|m| m.labels.is_empty()));
        assert!(
            plain
                .models
                .iter()
                .flat_map(|m| &m.fields)
                .all(|f| f.labels.is_empty() && f.option_labels.is_empty())
        );

        inst.install(&fleet_with_labels("0.9.0", FLEET_LABELS), "upload", "root")
            .unwrap();
        let m = fleet_meta(&d);
        assert_eq!(m.name, "Fleet", "the English name stays the source");
        assert_eq!(m.labels["de"], "Fuhrpark");
        assert_eq!(m.labels["fi"], "Autokanta");
        assert_eq!(m.descriptions["de"], "Fahrzeuge und Fahrer");
        assert!(m.description.starts_with("Vehicles, drivers"));
        let v = m.models.iter().find(|x| x.name == "fleet_vehicle").unwrap();
        assert_eq!(v.labels["de"], "Fahrzeug");
        let plate = v.fields.iter().find(|f| f.name == "plate").unwrap();
        assert_eq!(plate.labels["de"], "Kennzeichen");
        assert_eq!(plate.descriptions["de"], "Amtliches Kennzeichen");
        let state = v.fields.iter().find(|f| f.name == "state").unwrap();
        assert_eq!(state.option_labels["in_service"]["de"], "Im Einsatz");
        assert!(!state.option_labels.contains_key("maintenance"));
        let vin = v.fields.iter().find(|f| f.name == "vin").unwrap();
        assert!(vin.labels.is_empty() && vin.descriptions.is_empty());
        let dispatch = v
            .actions
            .iter()
            .find(|a| a.id == "fleet_vehicle.dispatch")
            .unwrap();
        assert_eq!(dispatch.labels["de"], "In Betrieb nehmen");
        assert_eq!(dispatch.labels["fi"], "Ota käyttöön");
        assert_eq!(
            dispatch.descriptions["de"],
            "Ein verfügbares Fahrzeug in Betrieb nehmen"
        );
        let back = v
            .actions
            .iter()
            .find(|a| a.id == "fleet_vehicle.return_to_pool")
            .unwrap();
        assert!(back.labels.is_empty());
        let driver = m
            .models
            .iter()
            .find(|x| x.name == "fleet_vehicle_driver")
            .unwrap();
        assert!(driver.labels.is_empty(), "untranslated models stay bare");
    }

    /// K46: what the limits enforced now make of the stored values, by command.
    #[test]
    fn stored_limits_reports_the_values_outside_the_limits_enforced_now() {
        let store = Store::open("memory:").unwrap();
        let (d, inst) = setup(&store);
        let pkg = "[module]
id = \"limlog\"
version = \"0.1.0\"
name = \"L\"
description = \"d\"
license = \"MIT\"
requires_core = \"^0.2.1\"
[[model]]
name = \"limlog_entry\"
description = \"d\"
read_group = \"limlog.user\"
write_group = \"limlog.user\"
[[model.field]]
name = \"code\"
description = \"d\"
class = \"none\"
max_length = 4
[[model.field]]
name = \"qty\"
description = \"d\"
class = \"none\"
kind = \"number\"
max = 9
[[model.field]]
name = \"done\"
description = \"d\"
class = \"none\"
kind = \"bool\"
";
        inst.install(pkg, "upload", "root").unwrap();
        // Written before the limits were set (stored directly, as an older version left them).
        for (id, code, qty) in [("1", "AB", 3), ("2", "ABCDEFG", 12), ("3", "", 9)] {
            let mut f = Fields::new();
            f.insert("code".into(), J::from(code));
            f.insert("qty".into(), J::from(qty));
            store.backend().insert("limlog_entry", id, &f).unwrap();
        }
        let r = call(&d, &admin(), "module.stored_limits", by_id("limlog")).unwrap();
        let rows = r.value.to_json()["stored_limits"].clone();
        let row = |f: &str| {
            rows.as_array()
                .unwrap()
                .iter()
                .find(|x| x["field"] == f)
                .cloned()
                .unwrap_or_else(|| panic!("no row for {f}: {rows}"))
        };
        let code = row("code");
        assert_eq!(
            (
                &code["max_length"],
                &code["records"],
                &code["outside"],
                &code["longest"]
            ),
            (&J::from(4), &J::from(3), &J::from(1), &J::from(7)),
            "{code}"
        );
        let qty = row("qty");
        assert_eq!(
            (&qty["max"], &qty["outside"]),
            (&J::from("9"), &J::from(1)),
            "{qty}"
        );
        assert!(qty["longest"].is_null(), "{qty}");
        // A field held to nothing is not listed.
        assert!(
            !rows
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["field"] == "done"),
            "{rows}"
        );
        // Only an administrator reads it; an unknown module is refused.
        assert!(
            call(
                &d,
                &Principal::user("sam", &["limlog.user"]),
                "module.stored_limits",
                by_id("limlog")
            )
            .is_err()
        );
        assert!(call(&d, &admin(), "module.stored_limits", by_id("nope")).is_err());
    }

    /// A package whose text field shows the label of an option of the select of another package
    /// (D52 amendment): `field` is the extra keys of the text field.
    fn fleet_log(version: &str, field: &str) -> String {
        format!(
            r#"
[module]
id = "fleetlog"
version = "{version}"
name = "Fleet log"
description = "What happened to a vehicle"
requires_core = "^0.2"

[module.dependencies]
fleet = ">=0.3, <1"

[[model]]
name = "fleetlog_entry"
description = "A log entry"
read_group = "fleetlog.user"
write_group = "fleetlog.manager"

  [[model.field]]
  name = "kind"
  description = "fuel or note"
  class = "none"

  [[model.field]]
  name = "text"
  description = "The fuel as a key, or a free note"
  class = "none"
  kind = "longtext"
  {field}
"#
        )
    }

    #[test]
    fn a_text_field_that_shows_an_option_installs_upgrades_and_rolls_back() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/fleet.toml"),
            "upload",
            "root",
        )
        .unwrap();
        // The reader may see the vehicles too: the target is named only to who may (K27).
        let reader = Principal::user("m", &["fleetlog.user", "fleetlog.manager", "fleet.user"]);
        let text = |d: &Dispatcher| {
            let m = d
                .meta(Surface::Rest, &reader)
                .into_iter()
                .find(|m| m.id == "fleetlog")?;
            let f = m.models[0]
                .fields
                .iter()
                .find(|f| f.name == "text")?
                .clone();
            Some((f.shows_option_of, f.shows_option_when, f.kind))
        };
        let shows = |w: &str| {
            format!("shows_option_of = \"fleet_vehicle.fuel\"\n  when = \"kind == \\\"{w}\\\"\"")
        };

        // The target is checked against what is installed, as a ref is.
        let refused = |field: &str| {
            inst.install(&fleet_log("0.1.0", field), "upload", "root")
                .unwrap_err()
        };
        let e = refused("shows_option_of = \"fleet_ghost.fuel\"");
        assert!(
            e.contains("fleetlog_entry.text shows_option_of refers to model fleet_ghost, which no dependency of fleetlog provides"),
            "{e}"
        );
        assert!(
            refused("shows_option_of = \"fleet_vehicle.plate\"")
                .contains("that is a text field; it must be a select field")
        );
        assert!(
            refused("shows_option_of = \"fleet_vehicle.nothing\"")
                .contains("fleet_vehicle has no field nothing")
        );
        assert!(
            refused("shows_option_of = \"fleet_vehicle.fuel\"\n  when = \"nothing == 1\"")
                .contains("no field `nothing`")
        );
        assert!(text(&d).is_none(), "nothing was installed");

        inst.install(&fleet_log("0.1.0", &shows("fuel")), "upload", "root")
            .unwrap();
        assert_eq!(
            text(&d).unwrap(),
            (
                Some("fleet_vehicle.fuel".to_string()),
                Some("kind == \"fuel\"".to_string()),
                "longtext"
            )
        );

        // An upgrade replaces the attribute, and the stored kind and values are untouched.
        inst.install(&fleet_log("0.2.0", &shows("energy")), "upload", "root")
            .unwrap();
        assert_eq!(text(&d).unwrap().1.as_deref(), Some("kind == \"energy\""));
        // Dropping the attribute is an upgrade too.
        inst.install(&fleet_log("0.3.0", ""), "upload", "root")
            .unwrap();
        assert_eq!(text(&d).unwrap().0, None);
        assert_eq!(text(&d).unwrap().2, "longtext");

        // Back to the version before, which is the one without it; then forward and restarted.
        inst.install(&fleet_log("0.4.0", &shows("fuel")), "upload", "root")
            .unwrap();
        assert_eq!(text(&d).unwrap().0.as_deref(), Some("fleet_vehicle.fuel"));
        inst.rollback("fleetlog", "root").unwrap();
        assert_eq!(text(&d).unwrap().0, None);
        inst.install(&fleet_log("0.5.0", &shows("fuel")), "upload", "root")
            .unwrap();
        let (d2, inst2) = setup(&store);
        assert!(inst2.load_installed().is_empty());
        assert_eq!(
            text(&d2).unwrap().0.as_deref(),
            Some("fleet_vehicle.fuel"),
            "registered again when the server starts"
        );
    }

    #[test]
    fn upgrades_replace_labels_and_a_restart_keeps_them() {
        let store = Store::new();
        let (d, inst) = setup(&store);
        inst.install(&fleet_with_labels("0.3.0", FLEET_LABELS), "upload", "root")
            .unwrap();
        let newer = FLEET_LABELS.replace("Fuhrpark", "Fahrzeugpark");
        inst.install(&fleet_with_labels("0.4.0", &newer), "upload", "root")
            .unwrap();
        assert_eq!(fleet_meta(&d).labels["de"], "Fahrzeugpark");
        // A new upload without labels is a package without translations.
        inst.install(&fleet_with_labels("0.5.0", ""), "upload", "root")
            .unwrap();
        assert!(fleet_meta(&d).labels.is_empty());
        inst.install(&fleet_with_labels("0.6.0", &newer), "upload", "root")
            .unwrap();

        // Restart: a new dispatcher over the same store loads the stored document.
        let (d2, inst2) = setup(&store);
        assert!(inst2.load_installed().is_empty());
        let m = fleet_meta(&d2);
        assert_eq!(m.labels["de"], "Fahrzeugpark");
        let plate = m.models[0]
            .fields
            .iter()
            .find(|f| f.name == "plate")
            .unwrap();
        assert_eq!(plate.labels["de"], "Kennzeichen");
    }

    /// B1: a module installed, upgraded or removed through one server process shows on the
    /// others at their next look, without a restart.
    #[test]
    fn modules_changed_through_one_process_follow_on_the_others() {
        let store = Store::new();
        let ((da, a), (db, b)) = (setup(&store), setup(&store));
        let manager = Principal::user("m", &["fleet.user", "fleet.manager"]);
        let visible = |d: &Dispatcher| {
            d.meta(Surface::Rest, &manager)
                .iter()
                .any(|m| m.id == "fleet")
        };
        let sync = |i: &Installer| {
            i.last_check_ms
                .store(0, std::sync::atomic::Ordering::Release);
            i.sync_modules();
        };
        a.install(&fleet_with_labels("0.3.0", FLEET_LABELS), "upload", "root")
            .unwrap();
        assert!(visible(&da));
        assert!(!visible(&db), "the other process has not looked yet");
        sync(&b);
        assert!(visible(&db), "installed through A, registered on B");
        assert_eq!(fleet_meta(&db).labels["de"], "Fuhrpark");
        // Looking again with nothing changed does nothing (and does not re-register).
        sync(&b);
        // An upgrade through A replaces the registration on B.
        let newer = FLEET_LABELS.replace("Fuhrpark", "Fahrzeugpark");
        a.install(&fleet_with_labels("0.4.0", &newer), "upload", "root")
            .unwrap();
        sync(&b);
        assert_eq!(fleet_meta(&db).labels["de"], "Fahrzeugpark");
        // An install through B is not undone by B's own next look, and A follows.
        b.install(&fleet_with_labels("0.5.0", &newer), "upload", "root")
            .unwrap();
        sync(&b);
        assert!(visible(&db));
        sync(&a);
        assert!(visible(&da));
        // A removal through A removes it on B.
        a.uninstall("fleet").unwrap();
        assert!(!visible(&da));
        assert!(visible(&db));
        sync(&b);
        assert!(!visible(&db), "uninstalled through A, gone on B");
        // The dispatcher's own entry points do the looking when the hook is set.
        a.install(&fleet_with_labels("0.6.0", &newer), "upload", "root")
            .unwrap();
        let hook = b.clone();
        db.set_sync_hook(Box::new(move || {
            hook.last_check_ms
                .store(0, std::sync::atomic::Ordering::Release);
            hook.sync_modules()
        }));
        assert!(visible(&db), "meta() syncs first");
    }

    /// B1, the throttle: a process looks at the shared counter at most once a second (docs/SIGN.md
    /// "Upgrade runbook": a change made by another process is followed within about a second). A
    /// look inside the second reads nothing and registers nothing; the first one after it does.
    #[test]
    fn a_process_looks_for_changed_modules_at_most_once_a_second() {
        use std::sync::atomic::Ordering;
        let store = Store::new();
        let ((_da, a), (db, b)) = (setup(&store), setup(&store));
        let manager = Principal::user("m", &["fleet.user", "fleet.manager"]);
        let visible = || {
            db.meta(Surface::Rest, &manager)
                .iter()
                .any(|m| m.id == "fleet")
        };
        // The installer's own monotonic clock, not the wall clock (O41): a stepped system clock
        // moves nothing here.
        let now = || b.clock_ms();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!(
            now() < wall / 2,
            "the look is timed on the installer's clock, not the milliseconds since 1970"
        );
        a.install(&fleet_with_labels("0.3.0", FLEET_LABELS), "upload", "root")
            .unwrap();
        // B looked half a second ago: three looks now change nothing, and the time of the last
        // look stays where it was (a look that did read would have stored the new time).
        let looked = now() - 500;
        b.last_check_ms.store(looked, Ordering::Release);
        for _ in 0..3 {
            b.sync_modules();
        }
        assert!(!visible(), "inside the second B reads nothing");
        assert_eq!(b.last_check_ms.load(Ordering::Acquire), looked);
        // B looked a little over a second ago: this one reads, registers and notes the time.
        b.last_check_ms.store(now() - 1100, Ordering::Release);
        b.sync_modules();
        assert!(visible(), "after the second B follows");
        let noted = b.last_check_ms.load(Ordering::Acquire);
        assert!(
            noted > looked,
            "the time of the look is noted: {noted} after {looked}"
        );
        // And the counter is current now, so the next look after a second reads and finds nothing.
        a.uninstall("fleet").unwrap();
        b.sync_modules();
        assert!(visible(), "inside the second again: still as it was");
        b.last_check_ms.store(now() - 1100, Ordering::Release);
        b.sync_modules();
        assert!(!visible(), "a second later the removal is followed");
    }

    #[test]
    fn uninstall_removes_the_labels_and_reinstall_restores_them() {
        let (d, inst) = setup(&Store::new());
        inst.install(&fleet_with_labels("0.3.0", FLEET_LABELS), "upload", "root")
            .unwrap();
        let manager = Principal::user("m", &["fleet.user", "fleet.manager"]);
        inst.uninstall("fleet").unwrap();
        assert!(
            d.meta(Surface::Rest, &manager)
                .iter()
                .all(|m| m.id != "fleet")
        );
        inst.install(&fleet_with_labels("0.3.0", FLEET_LABELS), "upload", "root")
            .unwrap();
        assert_eq!(fleet_meta(&d).labels["de"], "Fuhrpark");
    }

    #[test]
    fn an_old_marketplace_install_gains_the_bundled_labels_on_load() {
        let store = Store::new();
        let (_d, inst) = setup(&store);
        // As installed before packages carried translations: the English text, source marketplace.
        inst.install(
            include_str!("../../../../packages/fleet.toml"),
            "marketplace",
            "root",
        )
        .unwrap();
        let (d2, inst2) = setup(&store);
        assert!(inst2.load_installed().is_empty());
        let m = fleet_meta(&d2);
        for lang in ["de", "fr", "pl", "fi", "sv", "es"] {
            assert!(m.labels.contains_key(lang), "{lang}");
        }
        // An upload of the same text is the author's own and is left alone.
        let store = Store::new();
        let (_d, inst) = setup(&store);
        inst.install(
            include_str!("../../../../packages/fleet.toml"),
            "upload",
            "root",
        )
        .unwrap();
        let (d3, inst3) = setup(&store);
        assert!(inst3.load_installed().is_empty());
        assert!(fleet_meta(&d3).labels.is_empty());
    }

    #[test]
    fn bad_labels_in_an_upload_refuse_the_install() {
        let (d, inst) = setup(&Store::new());
        let bad = fleet_with_labels(
            "0.3.0",
            "[labels.de.model.fleet_vehicle.field.kennzeichen]\nlabel = \"x\"",
        );
        let e = inst.install(&bad, "upload", "root").unwrap_err();
        assert!(e.contains("no field \"kennzeichen\""), "{e}");
        assert!(!d.has_model("fleet_vehicle"), "nothing was installed");
    }
}
