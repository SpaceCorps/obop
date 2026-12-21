//! One dispatch path for every surface (D29, D31, D41): REST, MCP and CLI calls all end in
//! `Dispatcher::call`, which checks the surface, the permission (D18: user groups intersected
//! with token scopes for agents), restores masked input tokens (D40), runs the handler and
//! shapes the output through the masking policy.

pub mod audit;
pub mod locale;
mod shared;
pub use shared::Shared;
use shared::{Pending, Plans, Receipts};

pub use obop_masking::{PrincipalKind, RestoreError, Vault};
use obop_masking::{Restored, mode_for};
pub use obop_registry::Bound;
use obop_registry::labels::Texts;
use obop_registry::{FieldDef, Module, Transition, Translations};
use obop_types::MaskMode;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    /// A JSON number that is not a 64 bit integer (a float, or an integer too large), kept as
    /// written. No field kind accepts it, so a float never turns into a value by accident; a
    /// decimal is sent as a string (D72).
    Num(String),
    Text(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

impl Value {
    pub fn text(s: &str) -> Self {
        Self::Text(s.into())
    }
    pub fn map<const N: usize>(items: [(&str, Value); N]) -> Self {
        Self::Map(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Rest,
    Mcp,
    Cli,
}

/// The instance administrator group.
pub const ADMIN_GROUP: &str = "platform.admin";

/// A command group that every authenticated principal satisfies.
pub const ANY_GROUP: &str = "*";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub id: String,
    pub kind: PrincipalKind,
    /// Permission groups of the principal (for an agent: of the user it acts for).
    pub groups: HashSet<String>,
    /// Token scopes. `None` means unrestricted; agents must carry `Some`.
    pub scopes: Option<HashSet<String>>,
    /// A session that signed in without the second factor the instance requires (D53). It may
    /// only reach the two-factor enrolment routes; every command refuses it.
    pub mfa_limited: bool,
    /// The `device` record a mobile app's access token was issued to (the D64 amendment). Set only
    /// for such a token. A principal with a device is the person narrowed to some groups, and the
    /// device commands let it see and end that one device and no other.
    pub device: Option<String>,
    /// Set for a service principal only (D102): what its account allows it per minute, per bulk
    /// call and per upload window. The engines that enforce those limits read it from here.
    pub service: Option<ServiceLimits>,
}

/// The limits of a service account (D102 Decision 6). `0` for the bulk and upload limits means
/// none is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceLimits {
    /// Calls a minute, counted when the key is resolved.
    pub per_minute: u32,
    /// Bulk calls a minute (`bulk_create`, `bulk_upsert` and `bulk_delete`, one count).
    pub bulk_per_minute: u32,
    /// Uploads in ten minutes.
    pub uploads_per_10_minutes: u32,
}

impl Default for ServiceLimits {
    fn default() -> Self {
        Self {
            per_minute: 600,
            bulk_per_minute: 12,
            uploads_per_10_minutes: 40,
        }
    }
}

impl Principal {
    pub fn user(id: &str, groups: &[&str]) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::User,
            groups: set(groups),
            scopes: None,
            mfa_limited: false,
            device: None,
            service: None,
        }
    }

    /// A service account's principal (D102): `id` is `service:<name>`, `groups` are what an
    /// administrator gave the account. It is not a person, has no scopes and is not an agent.
    pub fn service(id: &str, groups: &[&str], limits: ServiceLimits) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Service,
            groups: set(groups),
            scopes: None,
            mfa_limited: false,
            device: None,
            service: Some(limits),
        }
    }

    pub fn agent(id: &str, on_behalf_groups: &[&str], scopes: &[&str]) -> Self {
        Self {
            id: id.into(),
            kind: PrincipalKind::Agent,
            groups: set(on_behalf_groups),
            scopes: Some(set(scopes)),
            mfa_limited: false,
            device: None,
            service: None,
        }
    }

    /// A person at the keyboard: a user principal that is not narrowed. The access token of a
    /// mobile app is also a user principal (it is the person's own client), but its scopes are
    /// narrowed to the groups the person handed over, and it must never manage the account
    /// itself: no password, no second factor, no passkey, no agent token, no approval.
    pub fn is_person(&self) -> bool {
        self.kind == PrincipalKind::User && self.scopes.is_none()
    }

    /// Effective permission: the group is held (`platform.admin` holds every group, so modules
    /// installed later need no re-granting) and, if scoped, the scope allows it. An agent's scopes
    /// always list concrete groups, so an admin's agent still gets only what it was scoped to.
    pub fn allows(&self, group: &str) -> bool {
        // A session limited to two-factor enrolment holds nothing (D53), not even `*`.
        if self.mfa_limited {
            return false;
        }
        // `*` means any signed-in principal (settings every user may read).
        if group == ANY_GROUP {
            return true;
        }
        let held = self.groups.contains(group) || self.groups.contains(ADMIN_GROUP);
        held && self.scopes.as_ref().is_none_or(|s| s.contains(group))
    }

    /// Whether the group is held by name (D103, P2), and usable: not through the instance
    /// administrator group, and, if scoped, allowed by the scope. This is what writing a read-only
    /// model asks for: an administrator does not write it by being an administrator, and an
    /// administrator's agent does not either. `*` is not a group anyone holds by name.
    pub fn holds_directly(&self, group: &str) -> bool {
        !self.mfa_limited
            && group != ANY_GROUP
            && self.groups.contains(group)
            && self.scopes.as_ref().is_none_or(|s| s.contains(group))
    }
}

/// Who is approving, under the prefix every handler already ignores and `call` strips from what
/// a client sends: the person's id, whether they hold the instance administrator group, and the
/// groups they hold (`Actor::of`, the same view of a principal that a generated handler gets).
/// A module that lets a role count only on top of a base group applies that rule to the approver
/// as well as to the caller.
fn stamp_approver(input: &mut Value, approver: &Principal) {
    if let Value::Map(m) = input {
        let a = Actor::of(approver);
        let prefix = format!("{}_approver", query::ACTOR_PREFIX);
        m.insert(prefix.clone(), Value::text(&approver.id));
        m.insert(format!("{prefix}_admin"), Value::Bool(a.admin));
        m.insert(
            format!("{prefix}_groups"),
            Value::List(a.groups.iter().map(|g| Value::text(g)).collect()),
        );
        // The groups the approver holds by name (D103, P2): the run of the plan writes a
        // read-only model only when both the proposer and the approver hold its write group by
        // name (`Actor::from_input`).
        m.insert(
            format!("{prefix}_direct"),
            Value::List(a.direct.iter().map(|g| Value::text(g)).collect()),
        );
    }
}

fn set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallError {
    UnknownCommand(String),
    /// The command is not exposed on this surface.
    NotOnSurface(String),
    Forbidden(String),
    /// A masked token in the input could not be restored.
    Restore(RestoreError),
    /// An agent proposed a command that needs human approval; approve `plan_id` to run it.
    ApprovalRequired {
        plan_id: String,
    },
    UnknownPlan(String),
    /// The plan was decided before this call reached it (D97): by whom (none for an expiry),
    /// when (RFC 3339) and how (`approved`, `rejected`, `failed`, `expired`). Given only to a
    /// person who may see the plan; anybody else gets `UnknownPlan`.
    AlreadyDecided {
        state: String,
        by: Option<String>,
        at: Option<String>,
    },
    /// The record is no longer at the version the caller read (D75). `current` is the version it
    /// has now. Nothing was written. Produced by `plan.approve` with a `seen_version` (D97).
    PreconditionFailed {
        current: i64,
    },
    /// The call ran and was refused. The text may start with a code of `errors::TABLE`
    /// (`code: message`); `errors::classify` is the only reader of it.
    Handler(String),
}

/// A refusal of a command or guard, as the error of the call. The text is the producer's, except
/// that a text which begins with a code of `errors::TABLE` that the call's own input begins with is
/// set apart (`errors::unforge`): the caller cannot choose the row of its own answer by what it
/// sends.
fn refusal(message: String, input: &Value) -> CallError {
    CallError::Handler(errors::unforge(message, input))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInfo {
    pub id: String,
    pub description: &'static str,
    pub permission_group: &'static str,
    pub needs_approval: bool,
    /// For a state transition (D48): the governed field and the values it moves between.
    pub transition: Option<Transition>,
    /// Display name per language (D52); empty in the command catalog, set in `meta`.
    pub labels: Texts,
    pub descriptions: Texts,
    /// `[model.action.ui]` (D95); `None` in the command catalog and when none is declared.
    pub ui: Option<Arc<obop_registry::ActionUi>>,
    /// Set in `meta` for a transition (#102): whether no other action of the model, whatever
    /// group may run it, moves the field out of the state this one reaches. The back office asks
    /// before such a step. It is decided here because `meta` lists only the caller's actions, and
    /// a step that a manager decides afterwards (a leave request) has a way out. `None` in the
    /// command catalog and for an action that is not a transition.
    pub one_way: Option<bool>,
    /// The command is about the model as a whole and takes no record id (`CommandDef::of_model`,
    /// docs/ISSUES.md U66): the record panel leaves it out.
    pub whole_model: bool,
}

/// What a guard decides about one call (D48).
#[derive(Debug, Default)]
pub struct Verdict {
    /// The input to run instead of the one received, when the guard normalised it (a default
    /// filled in).
    pub input: Option<Value>,
    /// Groups of the transitions this call implicitly runs. The caller already holds them (the
    /// guard checked); a human approving a proposal must hold them too.
    pub requires: Vec<&'static str>,
    /// The read-only models (D103, P2) the effects of this call write, as `(model, write group)`.
    /// The caller holds each write group by name (the guard checked); a human approving a
    /// proposal must hold it by name too, as for a direct write of the model.
    pub requires_direct: Vec<(&'static str, &'static str)>,
    /// An agent may only propose this call, although the command itself needs no approval.
    pub approval: bool,
    /// Transition actions to run before the command, so an implicit transition does everything
    /// the action does (a number assigned on posting), not only set the field.
    pub pre: Vec<Pre>,
}

/// An action the dispatcher runs ahead of an `update` that moves a governed field.
#[derive(Debug, Clone)]
pub struct Pre {
    /// Command id, `model.action`.
    pub command: String,
    pub input: Value,
    /// The governed field the action sets. When the action has a registered handler the field
    /// is dropped from the update, which would only repeat the write. So is every other field of
    /// `input` but `id` (the fields the action needs, D95).
    pub field: &'static str,
}

/// A pre-hook on one command, run by the dispatcher after the permission check and before the
/// call executes or is turned into a proposal. It sees the principal and the restored input and
/// may refuse with a message. It is re-run when a proposal is approved, because the record may
/// have changed since.
pub type Guard = Box<dyn Fn(&Principal, &Value) -> Result<Verdict, String> + Send + Sync>;

/// A check on one command that, unlike a [`Guard`], survives the command being registered again
/// (see [`Dispatcher::screen`]). It may refuse, or hand back the input to use instead.
pub type Screen = dyn Fn(&Principal, &Value) -> Result<Option<Value>, String> + Send + Sync;

struct Guarded {
    module: String,
    /// Mutating guards run under the dispatcher's transaction lock, so the check and the write
    /// of one call cannot interleave with another guarded call.
    serialize: bool,
    guard: Guard,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub value: Value,
    /// Fields withheld from this principal (`model.field`), so agents learn what they cannot see.
    pub denied: Vec<String>,
}

pub type Handler = Box<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// How a command's handler is registered.
#[derive(Clone, Copy)]
struct Kind {
    actor: bool,
    generated: bool,
    document: bool,
    /// The handler only reads, whatever the command is named (a document command that a GET route
    /// calls). The default is the rule of the name: only `get`, `list` and `search` read.
    reads: bool,
}

impl Kind {
    /// A handler a module wrote by hand.
    const HAND: Kind = Kind {
        actor: false,
        generated: false,
        document: false,
        reads: false,
    };
}

struct Registered {
    /// `model.command`.
    id: String,
    /// Id of the module that registered the command, for uninstall.
    module: String,
    description: &'static str,
    needs_approval: bool,
    model: &'static str,
    permission_group: &'static str,
    surfaces: obop_registry::Surfaces,
    transition: Option<Transition>,
    /// `search`: the handler returns `{rows, total}` and only the rows are shaped.
    envelope: bool,
    /// The handler is one of the generated ones: it needs to know who is calling (row-level
    /// access, the groups of effects), so the dispatcher puts the actor in its input.
    actor: bool,
    /// The command changes records.
    writes: bool,
    /// The handler is one of the generated ones, not one a module wrote by hand. Only the
    /// generated `update` and the generic handler of an action share a unit of work
    /// (`engine::implied`); a handler written by hand reads and writes the store itself.
    generated: bool,
    /// The command answers as a document (`register_document`, D102 Decision 19): a map of
    /// `status`, `body`, `content_type` and `headers` that a route with `Render::Document` sends as
    /// written. A person or a service is given it whole; an agent is given what the model's fields
    /// let through, which is nothing of it.
    document: bool,
    /// The command writes a read-only model (D103, P2): besides its own group, the caller must
    /// hold this group, the model's write group, by name. `None` for every other command.
    direct_group: Option<&'static str>,
    /// One of the commands of the model `plan` (D97): run by the dispatcher, not by `handler`,
    /// and left out of the metadata of the models.
    native: bool,
    /// Exists for a person at the keyboard only: any other principal is answered as for a
    /// command that does not exist, and the catalogue does not show it.
    person_only: std::sync::atomic::AtomicBool,
    handler: Handler,
}

impl Registered {
    fn is_person_only(&self) -> bool {
        self.person_only.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether `p` may call the command: its group, and for a command that writes a read-only
    /// model also the write group of the model by name (an administrator does not hold it).
    fn permits(&self, p: &Principal) -> bool {
        p.allows(self.permission_group) && self.direct_group.is_none_or(|g| p.holds_directly(g))
    }

    /// The refusal of a caller that holds the command's group and not the model's write group by
    /// name, for a command of a read-only model; `None` when the caller may go on.
    fn read_only_refusal(&self, p: &Principal) -> Option<String> {
        let g = self.direct_group?;
        if p.holds_directly(g) {
            return None;
        }
        Some(errors::coded(
            errors::code::DENIED,
            &format!(
                "{} is read-only: its records are written by the module that owns them, not by hand ({} is not held by name)",
                self.model, g
            ),
        ))
    }
}

/// Commands can be registered and removed while the server runs (module install and uninstall),
/// so the tables sit behind locks and handlers run on `Arc` clones taken out of the lock.
#[derive(Default)]
pub struct Dispatcher {
    /// Proposed calls waiting for approval: in memory, or shared between processes (B1).
    plans: Plans,
    /// Their receipts (D97).
    receipts: Receipts,
    /// The owner of an agent as the stored account says now (D97, after the review): an approved
    /// plan runs with the groups the owner still holds, and not at all when the account is
    /// disabled or gone. Unset (tests, embedding, `--dev-auth`): the plan's own copy.
    proposer_source: std::sync::OnceLock<plans::ProposerSource>,
    /// Run before commands, the catalogue and the metadata are looked up: lets the installer
    /// bring this process's modules in line with what another process installed (B1).
    sync_hook: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    shared: std::sync::OnceLock<Shared>,
    commands: std::sync::RwLock<HashMap<String, Arc<Registered>>>,
    /// Shared with the generated `delete` handler, which looks for records that refer to the
    /// one being deleted in every registered model.
    models: Arc<std::sync::RwLock<HashMap<String, ModelMeta>>>,
    /// Guards by command id (D48).
    guards: std::sync::RwLock<HashMap<String, Arc<Guarded>>>,
    /// Held across the guard and the handler of every mutating guarded call.
    txn: std::sync::Mutex<()>,
    /// Module ids in the order they were first registered, so the launcher is stable.
    order: std::sync::RwLock<Vec<String>>,
    /// Public declarations by model name, with the module that registered them (D50).
    public: std::sync::RwLock<HashMap<String, (String, PublicSpec)>>,
    /// Observers told about every command that succeeded (see `observe`).
    observers: std::sync::RwLock<Vec<(String, Arc<Observer>)>>,
    /// Uploads and downloads of images and files, created with the first module registered
    /// against a store (D60).
    blob_service: std::sync::OnceLock<Arc<BlobService>>,
    /// The wrappers of the `sign` package and the signer's door (D92), created with the first
    /// module registered against a store.
    sign_service: std::sync::OnceLock<Arc<sign::SignService>>,
    /// The reader of the instance brand (`brand::Reader`), created by `register_admin`; a
    /// dispatcher without one gives an inert reader (`Dispatcher::brand`).
    brand: std::sync::OnceLock<Arc<brand::Reader>>,
    /// Ids of commands that exist for a person only (see `person_only`); kept so a command
    /// registered again stays person-only.
    persons: std::sync::RwLock<std::collections::HashSet<String>>,
    /// Wrappers around a command's handler, by command id (see `around`).
    around: std::sync::RwLock<HashMap<String, Arc<Around>>>,
    /// Checks of the person approving a plan, by command id (see `before_approve`).
    before_approve: std::sync::RwLock<HashMap<String, Arc<BeforeApprove>>>,
    /// Screens by command id (see `screen`).
    screens: std::sync::RwLock<HashMap<String, Arc<Screen>>>,
    /// Models whose writes run under the transaction lock because a rule needs it: a unique
    /// field, a sequence, an effect, or being the target of one (D56, D57).
    lock_models: std::sync::RwLock<HashSet<String>>,
    /// The time sequences and `$now` use.
    clock: SharedClock,
    /// Set once a test replaced the clock.
    clock_replaced: Arc<std::sync::atomic::AtomicBool>,
    /// The time zone database and the platform zone (D72).
    zones: engine::SharedZones,
    /// The instance currency (D95 `$instance.currency`, `currency` in `/api/meta`); empty until
    /// set, which reads as [`DEFAULT_CURRENCY`].
    currency: Arc<std::sync::RwLock<String>>,
    /// The query pushdown of D76: the switch `OBOP_QUERY_PUSHDOWN` and what it learnt about the
    /// stores, read from the environment when the dispatcher is made.
    pushdown: Arc<pushdown::Settings>,
    /// Commands a module refuses for everyone (`refuse_always`): the metadata says the caller
    /// cannot do them (`can_delete: false`), so the interface agrees with the server.
    never: std::sync::RwLock<HashMap<String, String>>,
    /// Transitions without a `from` whose coded guard lets them start only in some states
    /// (`starts_only_in`, U76): command id to (module, states). `one_way` counts such an action
    /// as a way out of those states only.
    starts_in: std::sync::RwLock<HashMap<String, (String, Vec<String>)>>,
    /// The ids of the modules that the package installer registered (`as_package`): nothing else
    /// may register under them (K57), since the package's uninstall removes all that the id holds.
    packages: std::sync::RwLock<HashSet<String>>,
    /// The unique indexes of models whose module is compiled in and switched off (D98 C3): the
    /// data stays, and so do these, so that `orphaned_unique_indexes` does not offer them.
    kept_indexes: std::sync::RwLock<HashSet<String>>,
    /// The declared and automatic indexes (D78) of those models: not orphans either, so that
    /// `obop storage index prune` does not drop them while the module is off.
    kept_desired: std::sync::RwLock<Vec<obop_storage::DesiredIndex>>,
    /// Names no model may take because a route tree is served at `/api/<name>/` (D102 R1): the
    /// installer refuses a package that declares one (`reserve_model_names`).
    reserved_names: std::sync::RwLock<std::collections::BTreeSet<String>>,
    /// The routes and tree fallbacks that can be answered by an upstream service, with the owner
    /// each starts with (D102 R3): what `route_owner.set` checks an id against.
    route_targets: Arc<std::sync::RwLock<Vec<route_owner::RouteTarget>>>,
    /// Every route of every route tree the build declared, for `route_owner.status` (D102 R5).
    route_facts: Arc<std::sync::RwLock<Vec<route_owner::RouteFacts>>>,
}

/// What the route trees (D102 R1) need to know about a command before they bind a route to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandFacts {
    pub id: String,
    pub model: &'static str,
    pub permission_group: &'static str,
    /// The command is on the REST surface.
    pub rest: bool,
    /// An agent may only propose it; a service is refused it (D102 Decision 9).
    pub needs_approval: bool,
    /// The command changes records.
    pub writes: bool,
    /// The answer is a list of rows: a plain list (`list`) or, with `envelope`, `{rows, total}`
    /// (`search`).
    pub lists: bool,
    /// The list is wrapped as `{rows, total}`.
    pub envelope: bool,
    /// The answer is the report of a bulk command (`bulk_create`, `bulk_upsert`, `bulk_delete`),
    /// not a record of the model, so no field of the model can be picked from it.
    pub report: bool,
    /// The names a record of the command's model can carry in an answer (its fields, `id` and the
    /// system fields), sorted. `None` when no model definition is registered for the command's
    /// model: the shape of its answer is then the command's own and cannot be checked.
    pub output_fields: Option<Vec<String>>,
    /// The fields of the command's model that hold a stored file (an `image` or a `file`, D60),
    /// sorted: what a binary route (D102 R4) may serve from the answer.
    pub blob_fields: Vec<String>,
    /// The handler answers as a document (`Dispatcher::register_document` or
    /// `register_document_read`).
    pub document: bool,
}

thread_local! {
    /// The package whose registration runs on this thread (`Dispatcher::as_package`).
    static PACKAGE_SCOPE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The instance currency when none is configured (the first target is Germany, OR-7).
pub const DEFAULT_CURRENCY: &str = "EUR";

/// The clock of the engine; tests replace it to cross a year end.
#[derive(Clone)]
pub struct SharedClock(Arc<std::sync::RwLock<ClockFn>>);

impl Default for SharedClock {
    fn default() -> Self {
        Self(Arc::new(std::sync::RwLock::new(engine::system_clock())))
    }
}

/// A wrapper around a command's handler: it sees who calls and the input, and decides whether and
/// how to call the handler it wraps (the `&dyn Fn`). It runs only when the command really runs,
/// after the guards and after any approval, so a proposal an agent makes calls nothing outside.
pub type Around = dyn Fn(&Principal, &Value, &dyn Fn(&Value) -> Result<Value, String>) -> Result<Value, String>
    + Send
    + Sync;

/// A check of the person who approves a plan of a command (`Dispatcher::before_approve`): it sees
/// the approver and the plan's input, and its refusal leaves the plan as it is.
pub type BeforeApprove = dyn Fn(&Principal, &Value) -> Result<(), String> + Send + Sync;

/// What an observer sees of a command that succeeded: its id, who ran it, the input the handler
/// received and the raw output, before it was shaped for the caller.
pub type Observer = dyn Fn(&str, &Principal, &Value, &Value) + Send + Sync;

pub(crate) struct ModelMeta {
    pub(crate) def: Arc<obop_registry::ModelDef>,
    module: String,
    module_name: String,
    description: &'static str,
    pub(crate) fields: Vec<FieldDef>,
    module_description: String,
    /// The module's catalogue summary, categories and maturity (D55), for the interface.
    module_summary: String,
    /// `[module] home` and `launcher` (D95).
    module_ui: obop_registry::ModuleUi,
    module_categories: Vec<String>,
    module_maturity: String,
    /// The model's place in its module's declaration (`Module::models`): the interface lists
    /// models in this order, so an app opens on the model its module declares first.
    index: usize,
    translations: Arc<Translations>,
    /// The generated `create` and `update` are bound for this model (`register_crud`). An action
    /// effect writes a record the way those two commands do, for the caller, so it reaches only a
    /// model that has them: a model whose commands are hand-registered (the branding, the single
    /// sign-on provider, the settings, the logs) is changed by those commands alone, with their
    /// guards and their audit, and never by an effect of a package.
    pub(crate) generated_writes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    pub name: &'static str,
    pub description: &'static str,
    pub class: &'static str,
    pub personal_data: bool,
    /// Lowercase field kind (D47, D72): text, longtext, number, money, date, datetime, decimal,
    /// bool, select, ref, image or file.
    pub kind: &'static str,
    pub required: bool,
    /// Options of a `select`; empty for other kinds.
    pub options: Vec<&'static str>,
    /// Target model of a `ref`.
    pub to: Option<&'static str>,
    /// Largest upload in bytes of an `image` or `file` field.
    pub max_bytes: Option<usize>,
    /// Digits in all, digits after the point and the import rounding mode (`half_even`,
    /// `half_up`, `down`) of a `decimal` field (D72).
    pub precision: Option<u8>,
    pub scale: Option<u8>,
    pub round: Option<&'static str>,
    /// Label and description per language (D52); empty maps when untranslated.
    pub labels: Texts,
    pub descriptions: Texts,
    /// Select option -> language -> label.
    pub option_labels: BTreeMap<String, Texts>,
    /// A `date` or `datetime` of a typed model (D104, OR-47 (e)): it holds PostgreSQL's whole
    /// range, from 4714-11-24 BC (a date to 5874897-12-31 AD, an instant to 294276-12-31 AD) and
    /// `infinity` and `-infinity`, in the text PostgreSQL writes them in. Always false for another
    /// kind and for a model that is not typed, whose dates keep the years 0001 to 9999.
    pub wide_range: bool,
    /// The field is the target of an action: it moves only through the model's actions (D48).
    pub governed: bool,
    /// Computed from the record and its children when read; read-only (D57).
    pub computed: bool,
    /// No two records may share the value (D57).
    pub unique: bool,
    /// Numbered by the system (D57).
    pub sequence: bool,
    /// The numbers come from a gapless series (a posted entry, a receipt): the interface lists
    /// such records rather than putting them on a board.
    pub gapless: bool,
    /// A text field shown, in the back office, with the label of the option of the select field
    /// `model.field` that its value equals (D52 amendment). Display only: values are as stored.
    pub shows_option_of: Option<String>,
    /// The condition on the same record under which the label shows; the browser evaluates it.
    pub shows_option_when: Option<String>,
    /// `text` and `longtext` (D90): the most characters a written value has, the default of the
    /// kind when the field declares none (`None` for a computed or numbered field and every other
    /// kind), and the fewest, when the field declares a minimum.
    pub max_length: Option<u32>,
    pub min_length: Option<u32>,
    /// `number`, `money` and `decimal` (D90): the declared bounds, inclusive. A `decimal` bound is
    /// an exact decimal at the scale of the field.
    pub min: Option<Bound>,
    pub max: Option<Bound>,
    /// `text` (K45, U3): the named format every written value has (`currency_code`, `iban`,
    /// `vat_id`): the declared `pattern`, or `currency_code` for a text field named `currency`.
    pub pattern: Option<&'static str>,
    /// The limits the field declares as a parenthesised sentence for a description (OpenAPI, MCP),
    /// `(at most 2000 characters)` or `(from 0 to 100)`; empty when it declares none (the default
    /// of its kind is in `max_length`, not in the description).
    pub limits_note: String,
    /// The D95 hints: `default`, `fill_from`, `readonly`, `ref_filter` and `ui`; `None` when the
    /// field declares none.
    pub hints: Option<Arc<obop_registry::FieldHints>>,
}

impl FieldInfo {
    /// The regular expression for the text of a `decimal` field (OpenAPI and MCP `pattern`).
    pub fn decimal_pattern(&self) -> Option<String> {
        Some(obop_values::decimal::pattern(self.precision?, self.scale?))
    }

    /// The pattern of the rows of `bulk_create` and `obop import`: a decimal that rounds on
    /// import takes any number of fractional digits there.
    pub fn decimal_import_pattern(&self) -> Option<String> {
        let (p, s) = (self.precision?, self.scale?);
        Some(if self.round.is_some() {
            obop_values::decimal::import_pattern(p, s)
        } else {
            obop_values::decimal::pattern(p, s)
        })
    }

    /// A value that fits this decimal, for examples (`12.33`, `12` at scale 0, `0.33` for 2,2).
    pub fn decimal_example(&self) -> Option<String> {
        Some(obop_values::decimal::example(self.precision?, self.scale?))
    }
}

/// The row-level access rules of a model, for the interface (D58).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccessInfo {
    pub own: Option<&'static str>,
    pub via: Option<&'static str>,
    pub public_field: Option<&'static str>,
    pub shared_with: Option<&'static str>,
    /// The holders of any of these groups see every record.
    pub see_all: Vec<&'static str>,
    /// Whether this caller sees every record by `see_all` (or as the instance administrator), so a
    /// screen offers "Everyone" only to the people for whom it shows more than their own.
    pub sees_all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub name: String,
    pub description: &'static str,
    /// Fields this principal may read.
    pub fields: Vec<FieldInfo>,
    /// Commands beyond get, list, create and update that this principal may call.
    pub actions: Vec<CommandInfo>,
    /// The model is read-only (D103, P2): only its publisher, a direct holder of its write group,
    /// writes it. Said to every caller who may list it, also to one who cannot write it (which is
    /// everyone but the publisher), so the interface can say why nothing is offered.
    pub read_only: bool,
    pub can_create: bool,
    /// The caller may create many records at once (D70).
    pub can_bulk_create: bool,
    /// The caller may create or update many records at once, by id or by a unique key (D103).
    pub can_bulk_upsert: bool,
    /// The caller may delete many records at once (D103).
    pub can_bulk_delete: bool,
    pub can_update: bool,
    pub can_delete: bool,
    pub labels: Texts,
    pub descriptions: Texts,
    /// Records the caller sees are limited by these rules (D58); none: all of the model.
    pub access: Option<AccessInfo>,
    /// `[model.ui]` (D95); `None` when the model declares none.
    pub ui: Option<Arc<obop_registry::ModelUi>>,
    /// The child models drawn inside this model's form (D95): those the `resolve_child` rule finds
    /// (a model `<name>_<x>` with one ref to this one) and the declared ones, that the caller
    /// may list.
    pub children: Vec<obop_registry::ChildDecl>,
    /// The plural of the model's name per language (D95), English included when the module has
    /// an `en` label table.
    pub plurals: Texts,
    /// The immutability guard (D77), so an interface can show which records are locked; `None`
    /// when the model declares none.
    pub guard: Option<obop_registry::Guard>,
    /// The message of the guard per language (D52), empty when untranslated.
    pub guard_messages: Texts,
    /// The label of each filter the package declares, by its English label, per language (U10).
    pub filter_labels: BTreeMap<String, Texts>,
    /// The label of each form section the package declares, by its English label, per language
    /// (R17).
    pub section_labels: BTreeMap<String, Texts>,
    /// Action name -> the question of its `ui.confirm` per language (R17).
    pub confirm_labels: BTreeMap<String, Texts>,
    /// Action name -> the note of its `ui.done` per language (R17).
    pub done_labels: BTreeMap<String, Texts>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    pub id: String,
    pub name: String,
    /// English description; empty when the module declares none.
    pub description: String,
    pub labels: Texts,
    pub descriptions: Texts,
    /// The card summary per language (D52); empty when untranslated.
    pub summaries: Texts,
    /// The English card summary, the categories and the maturity (`stable`, `beta`,
    /// `experimental`) the module declares (D55); empty when it declares none.
    pub summary: String,
    pub categories: Vec<String>,
    pub maturity: String,
    /// Models in the module's declaration order (not alphabetical).
    pub models: Vec<ModelInfo>,
    /// `[module] home` and `launcher` (D95).
    pub ui: obop_registry::ModuleUi,
}

impl Dispatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Share this dispatcher's write lock and proposed plans with other server processes on the
    /// same database (B1): the lock becomes the backend's cross-process lock and plans become
    /// sealed, expiring records. Call once, before serving.
    pub fn set_shared(&self, backend: Arc<dyn obop_storage::Backend>, ring: obop_keys::KeyRing) {
        self.pushdown.set_ring(ring.clone());
        let _ = self.shared.set(Shared::new(backend, ring));
    }

    /// The backend shared with other processes, when `set_shared` was called.
    /// Set the function run at the start of `call`, `approve`, `catalog` and `meta`. It must be
    /// cheap when there is nothing to do.
    pub fn set_sync_hook(&self, hook: Box<dyn Fn() + Send + Sync>) {
        let _ = self.sync_hook.set(hook);
    }

    fn sync(&self) {
        if let Some(h) = self.sync_hook.get() {
            h();
        }
    }

    /// Bring this process's modules in line with the installed packages if another process
    /// changed them (the same look as `call`, `catalog` and `meta` make first): one counter read,
    /// at most once a second. For the public door of `sign` (D92), which is not reached through
    /// `call` and would otherwise follow a rollback or an update made by `obop modules ...` only
    /// when an authenticated call arrived.
    pub fn sync_installed_modules(&self) {
        self.sync();
    }

    /// The settings of the query pushdown (D76), for the server's start and the tests.
    pub fn query_pushdown(&self) -> &pushdown::Settings {
        &self.pushdown
    }

    pub fn shared_backend(&self) -> Option<Arc<dyn obop_storage::Backend>> {
        self.shared.get().map(|s| s.backend.clone())
    }

    /// The backend and key ring shared with other processes, when `set_shared` was called.
    pub fn shared_parts(&self) -> Option<(Arc<dyn obop_storage::Backend>, obop_keys::KeyRing)> {
        self.shared
            .get()
            .map(|s| (s.backend.clone(), s.ring.clone()))
    }

    fn txn_guard(&self) -> Result<shared::TxnGuard<'_>, CallError> {
        shared::txn_lock(self.shared.get(), &self.txn).map_err(CallError::Handler)
    }

    /// Run `f` under the transaction lock that every write of a locked model takes (one with a
    /// unique field, a sequence or an effect), so that no such write of another call comes
    /// between the steps of `f`; the calls `f` makes on this thread run under the same lock and
    /// do not wait for it. A handler that reads, works out and writes in several commands uses it
    /// (`stock_count.apply`, Q12). Across server processes the lock is the shared one.
    pub fn serialized<T>(&self, f: impl FnOnce() -> T) -> Result<T, String> {
        let _txn = shared::txn_lock(self.shared.get(), &self.txn)?;
        Ok(f())
    }

    /// What `tools/list`, `GET /api/commands` and CLI help show for this principal.
    pub fn catalog(&self, surface: Surface, p: &Principal) -> Vec<CommandInfo> {
        self.sync();
        self.visible(surface, p)
            .into_iter()
            .map(|id| {
                let c = self.commands.read().unwrap()[&id].clone();
                CommandInfo {
                    id,
                    description: c.description,
                    permission_group: c.permission_group,
                    needs_approval: c.needs_approval,
                    transition: c.transition,
                    labels: Texts::new(),
                    descriptions: Texts::new(),
                    ui: None,
                    one_way: None,
                    whole_model: false,
                }
            })
            .collect()
    }

    /// The commands this principal may call on `surface` that [`Dispatcher::meta`] does not
    /// describe: every command of a model without a visible `list` (the settings, the import map,
    /// the instance update, a module plan ...), sorted by id. A command that a module refuses for
    /// everyone (`refuse_always`) is left out. `obop openapi` and `GET /api/openapi.json` describe
    /// these from here (K26), so the document names every command the token can run. The plan
    /// commands (D97) are left out: they have their own shapes (`openapi::describe_plans`), and a
    /// person-only command is no command at all to anyone else.
    pub fn commands_outside_meta(&self, surface: Surface, p: &Principal) -> Vec<CommandInfo> {
        self.sync();
        let cmds = self.commands.read().unwrap();
        let never = self.never.read().unwrap();
        let visible = |c: &Registered| {
            on_surface(c.surfaces, surface)
                && c.permits(p)
                && (!c.is_person_only() || p.is_person())
        };
        // A command of group `*` that the kind of token can never use is left out, as from the
        // catalogues (L17).
        let listed = |model: &str| {
            let id = format!("{model}.list");
            devices::usable(&id, p) && cmds.get(&id).is_some_and(|l| visible(l))
        };
        let mut out: Vec<CommandInfo> = cmds
            .iter()
            .filter(|(id, c)| {
                visible(c)
                    && !c.native
                    && devices::usable(id, p)
                    && !never.contains_key(*id)
                    && !listed(c.model)
            })
            .map(|(id, c)| CommandInfo {
                id: id.clone(),
                description: c.description,
                permission_group: c.permission_group,
                needs_approval: c.needs_approval,
                transition: c.transition,
                labels: Texts::new(),
                descriptions: Texts::new(),
                ui: None,
                one_way: None,
                whole_model: false,
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// What the UI renders from: the modules, models, readable fields and actions this principal
    /// can see. A model appears only if its `list` command is visible, and a field only if the
    /// principal may read it, so metadata never reveals what data would not.
    pub fn meta(&self, surface: Surface, p: &Principal) -> Vec<ModuleInfo> {
        let actor = engine::Actor::of(p);
        self.sync();
        let cmds = self.commands.read().unwrap();
        let models = self.models.read().unwrap();
        let order = self.order.read().unwrap();
        let visible = |c: &Registered| {
            on_surface(c.surfaces, surface)
                && c.permits(p)
                && (!c.is_person_only() || p.is_person())
        };
        // Whether the caller may see the target of a `shows_option_of` (K27).
        let sees_target = |s: &obop_registry::ShowsOption| {
            cmds.get(&format!("{}.list", s.model))
                .is_some_and(|r| visible(r))
                && models.get(&s.model).is_some_and(|tm| {
                    tm.fields
                        .iter()
                        .any(|tf| tf.name == s.field.as_str() && p.allows(tf.permission_group))
                })
        };
        let mut out = Vec::new();
        for module in order.iter() {
            let mut infos = Vec::new();
            let mut names: Vec<&String> = models
                .iter()
                .filter(|(_, m)| &m.module == module)
                .map(|(n, _)| n)
                .collect();
            // The module's declaration order, so the first model is the one it declares first.
            names.sort_by_key(|n| (models[n.as_str()].index, n.as_str()));
            for name in names {
                let m = &models[name];
                let Some(list) = cmds.get(&format!("{name}.list")) else {
                    continue;
                };
                // The plans (D97) are no records: their commands have their own shapes.
                if !visible(list) || list.native || !devices::usable(&format!("{name}.list"), p) {
                    continue;
                }
                let never = self.never.read().unwrap();
                let starts_in = self.starts_in.read().unwrap();
                let can = |c: &str| {
                    let id = format!("{name}.{c}");
                    !never.contains_key(&id)
                        && devices::usable(&id, p)
                        && cmds.get(&id).is_some_and(|r| visible(r))
                };
                let mut actions: Vec<CommandInfo> = cmds
                    .iter()
                    .filter(|(id, c)| {
                        c.model == name.as_str()
                            && id.starts_with(&format!("{name}."))
                            && !m.def.is_generated_command(&id[name.len() + 1..])
                            && visible(c)
                            && devices::usable(id, p)
                    })
                    .map(|(id, c)| {
                        let tr = m
                            .translations
                            .models
                            .get(name.as_str())
                            .and_then(|t| t.actions.get(&id[name.len() + 1..]));
                        CommandInfo {
                            id: id.clone(),
                            description: c.description,
                            permission_group: c.permission_group,
                            needs_approval: c.needs_approval,
                            transition: c.transition,
                            labels: tr.map(|t| t.labels.clone()).unwrap_or_default(),
                            descriptions: tr.map(|t| t.descriptions.clone()).unwrap_or_default(),
                            ui: m
                                .def
                                .commands
                                .iter()
                                .find(|d| d.name == &id[name.len() + 1..])
                                .and_then(|d| d.ui.clone()),
                            whole_model: m
                                .def
                                .commands
                                .iter()
                                .any(|d| d.name == &id[name.len() + 1..] && d.whole_model),
                            one_way: c.transition.map(|t| {
                                // Every action of the model counts, also one this caller may not
                                // run; one refused for everyone does not.
                                !cmds.iter().any(|(oid, o)| {
                                    oid != id
                                        && o.model == name.as_str()
                                        && !never.contains_key(oid)
                                        && o.transition.is_some_and(|ot| {
                                            ot.field == t.field
                                                && ot.to != t.to
                                                && match ot.from {
                                                    Some(f) => f == t.to,
                                                    // A from-less action whose guard says where
                                                    // it may start (U76).
                                                    None => starts_in.get(oid).is_none_or(
                                                        |(_, states)| {
                                                            states.iter().any(|s| s == t.to)
                                                        },
                                                    ),
                                                }
                                        })
                                })
                            }),
                        }
                    })
                    .collect();
                // The order of `ModelDef::commands`: the module declares its actions in the
                // order a record moves through them.
                let place = |id: &str| {
                    let short = &id[name.len() + 1..];
                    m.def
                        .commands
                        .iter()
                        .position(|c| c.name == short)
                        .unwrap_or(usize::MAX)
                };
                actions.sort_by(|a, b| (place(&a.id), &a.id).cmp(&(place(&b.id), &b.id)));
                let mtr = m.translations.models.get(name.as_str());
                // Whether anything takes this model's fields as input: the generated `create` and
                // `update` (where the field limits are checked, D90), or a `create` or `update` of
                // its own. A model with neither (the module list, the security log) is output
                // only, and states no limit that nothing would hold (K44 b).
                // A command refused for everyone (`refuse_always`) holds no limit either: a model
                // whose create and update are both refused (the deliveries of `mail`) is output
                // only too.
                let written = ["create", "update"].iter().any(|c| {
                    let id = format!("{name}.{c}");
                    cmds.contains_key(&id) && !never.contains_key(&id)
                });
                infos.push(ModelInfo {
                    ui: m.def.ext.ui.clone(),
                    children: {
                        let all: Vec<&obop_registry::ModelDef> =
                            models.values().map(|x| &*x.def).collect();
                        obop_registry::ui::children_of(&m.def, &all)
                            .into_iter()
                            .filter(|c| {
                                cmds.get(&format!("{}.list", c.model))
                                    .is_some_and(|r| visible(r))
                            })
                            .collect()
                    },
                    plurals: mtr.map(|t| t.plurals.clone()).unwrap_or_default(),
                    guard: m.def.ext.guard.clone(),
                    guard_messages: mtr.map(|t| t.guard.clone()).unwrap_or_default(),
                    filter_labels: m
                        .def
                        .ui()
                        .map(|u| {
                            u.filters
                                .iter()
                                .filter_map(|f| {
                                    let key = obop_registry::labels::filter_key(&f.label);
                                    let t = mtr.and_then(|t| t.filters.get(&key))?;
                                    Some((f.label.clone(), t.clone()))
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    section_labels: m
                        .def
                        .ui()
                        .map(|u| {
                            u.sections
                                .iter()
                                .filter_map(|x| {
                                    let key = obop_registry::labels::filter_key(&x.label);
                                    let t = mtr.and_then(|t| t.sections.get(&key))?;
                                    Some((x.label.clone(), t.clone()))
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    confirm_labels: mtr.map(|t| t.confirms.clone()).unwrap_or_default(),
                    done_labels: mtr.map(|t| t.dones.clone()).unwrap_or_default(),
                    name: name.clone(),
                    description: m.description,
                    labels: mtr.map(|t| t.entry.labels.clone()).unwrap_or_default(),
                    descriptions: mtr
                        .map(|t| t.entry.descriptions.clone())
                        .unwrap_or_default(),
                    fields: m
                        .fields
                        .iter()
                        .filter(|f| p.allows(f.permission_group))
                        .map(|f| {
                            let ftr = mtr.and_then(|t| t.fields.get(f.name));
                            FieldInfo {
                                name: f.name,
                                description: f.description,
                                class: f.class.map_or("none", |c| c.as_str()),
                                personal_data: f.personal_data,
                                kind: f.kind.name(),
                                required: f.required,
                                options: f.kind.options().to_vec(),
                                to: f.kind.target(),
                                max_bytes: f.kind.max_bytes(),
                                precision: f.kind.decimal_shape().map(|(p, _, _)| p),
                                scale: f.kind.decimal_shape().map(|(_, s, _)| s),
                                round: f
                                    .kind
                                    .decimal_shape()
                                    .and_then(|(_, _, r)| r)
                                    .map(|r| r.name()),
                                labels: ftr.map(|t| t.entry.labels.clone()).unwrap_or_default(),
                                descriptions: ftr
                                    .map(|t| t.entry.descriptions.clone())
                                    .unwrap_or_default(),
                                option_labels: ftr.map(|t| t.options.clone()).unwrap_or_default(),
                                wide_range: m.def.ext.typed.is_some()
                                    && matches!(f.kind.name(), "date" | "datetime"),
                                governed: m.def.governed_fields().contains(&f.name),
                                computed: f.computed.is_some(),
                                unique: f.unique.is_some() || f.sequence.is_some(),
                                sequence: f.sequence.is_some(),
                                gapless: f.sequence.as_ref().is_some_and(|s| s.gapless),
                                // Named only to a caller who may list the target model and
                                // read the select field, so the attribute does not tell
                                // anybody else that the field exists (K27).
                                shows_option_of: f
                                    .shows_option
                                    .as_ref()
                                    .filter(|s| sees_target(s))
                                    .map(|s| s.target()),
                                shows_option_when: f
                                    .shows_option
                                    .as_ref()
                                    .filter(|s| sees_target(s))
                                    .and_then(|s| s.when.as_ref())
                                    .map(|w| w.source.clone()),
                                // The limits are those `create` and `update` hold; a model
                                // written only by handlers of its own (the module list, the
                                // security log) states none it does not enforce (K44 b).
                                max_length: f.effective_max_length().filter(|_| written),
                                min_length: f.effective_min_length().filter(|_| written),
                                min: f.lower_bound().filter(|_| written),
                                max: f.upper_bound().filter(|_| written),
                                pattern: f
                                    .effective_pattern()
                                    .map(|p| p.name())
                                    .filter(|_| written),
                                limits_note: if written {
                                    f.limits_note()
                                } else {
                                    String::new()
                                },
                                hints: f.hints.clone(),
                            }
                        })
                        .collect(),
                    actions,
                    read_only: m.def.ext.read_only,
                    can_create: can("create"),
                    can_bulk_create: can("bulk_create"),
                    // A bulk write runs the guards of the single commands per row, so a model whose
                    // single commands are all refused for everyone offers it to nobody.
                    can_bulk_upsert: can("bulk_upsert") && (can("create") || can("update")),
                    can_bulk_delete: can("bulk_delete") && can("delete"),
                    can_update: can("update"),
                    can_delete: can("delete"),
                    access: m
                        .def
                        .access
                        .as_ref()
                        .filter(|a| !a.is_empty())
                        .map(|a| AccessInfo {
                            own: a.own,
                            via: a.via,
                            public_field: a.public_field,
                            shared_with: a.shared_with,
                            see_all: a.see_all.clone(),
                            sees_all: a.see_all.iter().any(|g| actor.holds(g)) || actor.admin,
                        }),
                });
            }
            if !infos.is_empty() {
                let first = models.values().find(|m| &m.module == module);
                let name = first
                    .map(|m| m.module_name.clone())
                    .unwrap_or_else(|| module.clone());
                let (description, labels, descriptions, summaries) =
                    first.map_or_else(Default::default, |m| {
                        (
                            m.module_description.clone(),
                            m.translations.module.labels.clone(),
                            m.translations.module.descriptions.clone(),
                            m.translations.summaries.clone(),
                        )
                    });
                let (summary, categories, maturity) = first.map_or_else(Default::default, |m| {
                    (
                        m.module_summary.clone(),
                        m.module_categories.clone(),
                        m.module_maturity.clone(),
                    )
                });
                let ui = first.map(|m| m.module_ui.clone()).unwrap_or_default();
                out.push(ModuleInfo {
                    ui,
                    id: module.clone(),
                    name,
                    description,
                    labels,
                    descriptions,
                    summaries,
                    summary,
                    categories,
                    maturity,
                    models: infos,
                });
            }
        }
        out
    }

    /// Run `f`, which registers the package module `id` (its generated commands, transitions,
    /// guards and public entries): the id is the package's from now on, until the module is
    /// unregistered, and only registrations made inside such a call may use it. A module of the
    /// program that is registered under the id of a package is a programming error and panics
    /// (K57): the package's uninstall would take its commands with it.
    pub fn as_package<T>(&self, id: &str, f: impl FnOnce() -> T) -> T {
        self.packages.write().unwrap().insert(id.to_string());
        let previous = PACKAGE_SCOPE.with(|s| s.borrow_mut().replace(id.to_string()));
        struct Restore(Option<String>);
        impl Drop for Restore {
            fn drop(&mut self) {
                let p = self.0.take();
                PACKAGE_SCOPE.with(|s| *s.borrow_mut() = p);
            }
        }
        let _restore = Restore(previous);
        f()
    }

    /// Refuse a registration under `module` when a package holds that id and the registration is
    /// not the package's own (`as_package`).
    fn claim(&self, module: &str) {
        if self.packages.read().unwrap().contains(module)
            && PACKAGE_SCOPE.with(|s| s.borrow().as_deref() != Some(module))
        {
            panic!(
                "{module} is the id of an installed package: a module of the program cannot be registered under it"
            );
        }
    }

    /// Bind a handler to a command declared in `module`'s registry metadata. A handler for an
    /// undeclared command is a programming error: the surface is generated from the registry.
    pub fn register(&self, module: &Module, model: &str, command: &str, handler: Handler) {
        self.register_inner(module, model, command, handler, Kind::HAND);
    }

    /// Like `register`, for a handler that answers as a document (`crate::document`, D102
    /// Decision 19). The answer is a map of `status`, `body`, `content_type` and `headers`: the
    /// body is text that the handler wrote and obop cannot read into, so the output gate that
    /// withholds every key a model does not declare is not applied to it, for a person or a
    /// service (whose reading is by the command's group, as for every command). An agent is still
    /// shaped by the model's fields, so what it is given is nothing of the map. A map whose
    /// keys are all among the document's four is left whole even when a rule is broken (the route
    /// refuses it and logs the rule); a map with any other key is shaped like any answer, so
    /// nothing a handler wrote outside the model gets out. A route with `Render::Document` needs
    /// such a command.
    pub fn register_document(&self, module: &Module, model: &str, command: &str, handler: Handler) {
        self.register_inner(
            module,
            model,
            command,
            handler,
            Kind {
                document: true,
                ..Kind::HAND
            },
        );
    }

    /// Like `register_document`, for a handler that only reads: it changes no record, so a route
    /// with the method GET (which also answers HEAD) may call it, whatever the command is named. A
    /// hand-written command counts as one that changes records unless it is named `get`, `list` or
    /// `search`, and the check at start of a route refuses GET for such a command. The caller of
    /// this function says the handler does not write; obop does not enforce it, as it does not for
    /// the commands with those three names.
    pub fn register_document_read(
        &self,
        module: &Module,
        model: &str,
        command: &str,
        handler: Handler,
    ) {
        self.register_inner(
            module,
            model,
            command,
            handler,
            Kind {
                document: true,
                reads: true,
                ..Kind::HAND
            },
        );
    }

    /// Like `register`, for a handler that decides by the roles of the caller: the dispatcher
    /// stamps the actor into its input (`Actor::from_input` reads it back), the way it does for the
    /// generated handlers. A client cannot send these keys.
    pub fn register_with_actor(
        &self,
        module: &Module,
        model: &str,
        command: &str,
        handler: Handler,
    ) {
        self.register_inner(
            module,
            model,
            command,
            handler,
            Kind {
                actor: true,
                ..Kind::HAND
            },
        );
    }

    /// Like `register`, for the generated handlers, which read the caller from their input.
    pub(crate) fn register_generic(
        &self,
        module: &Module,
        model: &str,
        command: &str,
        handler: Handler,
    ) {
        self.register_inner(
            module,
            model,
            command,
            handler,
            Kind {
                actor: true,
                generated: true,
                document: false,
                reads: false,
            },
        );
    }

    fn register_inner(
        &self,
        module: &Module,
        model: &str,
        command: &str,
        handler: Handler,
        kind: Kind,
    ) {
        let Kind {
            actor,
            generated,
            document,
            reads,
        } = kind;
        self.claim(&module.id);
        // The generated `create` and `update` are what lets an effect write the model.
        let generated_write = generated && matches!(command, "create" | "update");
        let (index, m) = module
            .models
            .iter()
            .enumerate()
            .find(|(_, m)| m.name == model)
            .unwrap_or_else(|| panic!("{}: no model {model}", module.id));
        let c = m
            .all_commands()
            .into_iter()
            .find(|c| c.name == command)
            .unwrap_or_else(|| panic!("{}.{model}: command {command} is not declared", module.id));
        {
            let mut models = self.models.write().unwrap();
            // Each command registered replaces the entry, so the mark is carried over.
            let generated_writes = generated_write
                || models
                    .get(m.name)
                    .is_some_and(|before| before.generated_writes);
            models.insert(
                m.name.to_string(),
                ModelMeta {
                    def: Arc::new(m.clone()),
                    module: module.id.clone(),
                    module_name: module.name.clone(),
                    module_description: module.description.clone(),
                    module_summary: module.meta.summary.clone(),
                    module_ui: module.meta.ui.clone(),
                    module_categories: module.meta.categories.clone(),
                    module_maturity: module.meta.maturity.clone(),
                    index,
                    translations: module.translations.clone(),
                    description: m.description,
                    fields: m.fields.clone(),
                    generated_writes,
                },
            );
        }
        {
            let mut order = self.order.write().unwrap();
            if !order.contains(&module.id) {
                order.push(module.id.clone());
            }
        }
        self.commands.write().unwrap().insert(
            format!("{model}.{command}"),
            Arc::new(Registered {
                id: format!("{model}.{command}"),
                module: module.id.clone(),
                description: crate::import_map::describe(m.name, command)
                    .or_else(|| crate::brand::describe(m.name, command))
                    .or_else(|| crate::plans::describe(m.name, command))
                    .unwrap_or(c.description),
                needs_approval: c.needs_approval,
                model: m.name,
                permission_group: c.permission_group,
                surfaces: c.surfaces,
                transition: c.transition,
                // `search` returns {rows, total} and the bulk commands a report: only rows are shaped.
                envelope: matches!(
                    command,
                    "search" | "bulk_create" | "bulk_upsert" | "bulk_delete"
                ),
                actor,
                writes: !reads && !matches!(command, "get" | "list" | "search"),
                generated,
                document,
                // Everything of a read-only model that is not a read is held to the publisher:
                // the generated writing commands and every action (D103, P2).
                direct_group: (m.ext.read_only
                    && !matches!(command, "get" | "list" | "search" | "history"))
                .then_some(m.write_group),
                native: false,
                person_only: std::sync::atomic::AtomicBool::new(
                    self.persons
                        .read()
                        .unwrap()
                        .contains(&format!("{model}.{command}")),
                ),
                handler,
            }),
        );
    }

    /// Attach a guard to the command `id` (`model.command`) of `module`. It is removed with the
    /// module. `serialize` makes the call hold the transaction lock from guard to handler.
    pub fn register_guard(&self, module: &str, id: &str, serialize: bool, guard: Guard) {
        self.claim(module);
        self.guards.write().unwrap().insert(
            id.to_string(),
            Arc::new(Guarded {
                module: module.into(),
                serialize,
                guard,
            }),
        );
    }

    /// Like `register_guard`, but keeps the guard already on the command (the generated one):
    /// that one runs first, and `guard` then sees the input it produced. The verdicts combine.
    /// A module uses this to add rules that need the caller (ownership of a record) without
    /// replacing what the registry metadata implies.
    pub fn add_guard(&self, module: &str, id: &str, serialize: bool, guard: Guard) {
        self.claim(module);
        let mut guards = self.guards.write().unwrap();
        let inner = guards.get(id).cloned();
        let combined: Guard = match inner {
            None => guard,
            Some(first) => Box::new(move |p, input| {
                let mut v = (first.guard)(p, input)?;
                let seen = v.input.take();
                let second = guard(p, seen.as_ref().unwrap_or(input))?;
                v.requires.extend(second.requires);
                v.requires_direct.extend(second.requires_direct);
                v.approval |= second.approval;
                v.pre.extend(second.pre);
                v.input = second.input.or(seen);
                Ok(v)
            }),
        };
        let serialize = serialize || guards.get(id).is_some_and(|g| g.serialize);
        guards.insert(
            id.to_string(),
            Arc::new(Guarded {
                module: module.into(),
                serialize,
                guard: combined,
            }),
        );
    }

    /// Like `add_guard`, but the new guard runs first: it sees the input as it came in, and the
    /// guard already on the command (the generated one) sees what it produced. A module uses this
    /// for the rule that decides what a caller may know exists: a record they may not see must
    /// answer as a record that does not exist, which the generated guard would otherwise refuse
    /// in its own words (it names the state, the referrers, the group).
    pub fn prepend_guard(&self, module: &str, id: &str, serialize: bool, guard: Guard) {
        self.claim(module);
        let mut guards = self.guards.write().unwrap();
        let inner = guards.get(id).cloned();
        let combined: Guard = match inner {
            None => guard,
            Some(second) => Box::new(move |p, input| {
                let mut v = guard(p, input)?;
                let seen = v.input.take();
                let next = (second.guard)(p, seen.as_ref().unwrap_or(input))?;
                v.requires.extend(next.requires);
                v.requires_direct.extend(next.requires_direct);
                v.approval |= next.approval;
                v.pre.extend(next.pre);
                v.input = next.input.or(seen);
                Ok(v)
            }),
        };
        let serialize = serialize || guards.get(id).is_some_and(|g| g.serialize);
        guards.insert(
            id.to_string(),
            Arc::new(Guarded {
                module: module.into(),
                serialize,
                guard: combined,
            }),
        );
    }

    /// Check the person who approves a plan of command `id` before the plan is spent (U7): a rule
    /// about the approver (a claimant may not approve their own claim) refuses there, so the plan
    /// stays for someone else to approve. Like a wrapper it survives the command being registered
    /// again; the wrapper should still hold the rule for a direct call.
    pub fn before_approve(&self, id: &str, check: Box<BeforeApprove>) {
        self.before_approve
            .write()
            .unwrap()
            .insert(id.to_string(), Arc::from(check));
    }

    /// Wrap the handler of command `id` (`model.command`). The wrapper survives the command being
    /// registered again, which happens when a package is reinstalled. Used where a command has
    /// to do something outside the store that must succeed or fail with it, such as returning
    /// money before an order is marked refunded (D62). A second wrapper for the same id replaces
    /// the first.
    pub fn around(&self, id: &str, wrapper: Box<Around>) {
        self.around_inner(id, wrapper);
    }

    /// Make command `id` exist for a person at the keyboard only: any other principal (an agent,
    /// a narrowed token, a phone app) is answered as for a command that does not exist, and the
    /// REST, MCP and CLI catalogues do not show it to them. Survives the command being
    /// registered again.
    pub fn person_only(&self, id: &str) {
        self.persons.write().unwrap().insert(id.to_string());
        if let Some(c) = self.commands.read().unwrap().get(id) {
            c.person_only
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn around_inner(&self, id: &str, wrapper: Box<Around>) {
        self.around
            .write()
            .unwrap()
            .insert(id.to_string(), Arc::from(wrapper));
    }

    /// Check command `id` after its guard, in `call` and, for an agent's proposal, in `approve`
    /// **before the plan is spent**: a screen that refuses at approval leaves the plan in place for
    /// another approver. The input carries the approver's stamp there (`stamp_approver`), and what
    /// a screen hands back at the call is what a proposal stores. Like `around`, it survives the
    /// command being registered again; a second screen for the same id replaces the first.
    pub fn screen(&self, id: &str, screen: Box<Screen>) {
        self.screens
            .write()
            .unwrap()
            .insert(id.to_string(), Arc::from(screen));
    }

    fn run_screen(&self, id: &str, p: &Principal, input: &mut Value) -> Result<(), CallError> {
        let screen = self.screens.read().unwrap().get(id).cloned();
        if let Some(s) = screen
            && let Some(i) = s(p, input).map_err(|m| refusal(m, input))?
        {
            *input = i;
        }
        Ok(())
    }

    /// Be told about every command that succeeds, with the module that owns the observer (removed
    /// with it). Observers run inside the call, under the dispatcher's locks: they must be quick
    /// and must not call the dispatcher; hand the work to another thread.
    pub fn observe(&self, module: &str, observer: Box<Observer>) {
        self.claim(module);
        self.observers
            .write()
            .unwrap()
            .push((module.to_string(), Arc::from(observer)));
    }

    /// The field definitions of a registered model, including those a principal could not read.
    /// For components that apply their own policy by data class (connectors).
    pub fn model_fields(&self, model: &str) -> Option<Vec<FieldDef>> {
        self.models
            .read()
            .unwrap()
            .get(model)
            .map(|m| m.fields.clone())
    }

    /// The definition of a registered model (fields, groups, commands).
    pub fn model_def(&self, model: &str) -> Option<obop_registry::ModelDef> {
        self.models
            .read()
            .unwrap()
            .get(model)
            .map(|m| (*m.def).clone())
    }

    /// Remove every command a module registered. Its data stays in the store.
    pub fn unregister_module(&self, module: &str) {
        self.public.write().unwrap().retain(|_, (m, _)| m != module);
        self.observers.write().unwrap().retain(|(m, _)| m != module);
        self.guards
            .write()
            .unwrap()
            .retain(|_, g| g.module != module);
        let mut cmds = self.commands.write().unwrap();
        let models: HashSet<&str> = cmds
            .values()
            .filter(|c| c.module == module)
            .map(|c| c.model)
            .collect();
        let models: Vec<String> = models.into_iter().map(String::from).collect();
        cmds.retain(|_, c| c.module != module);
        drop(cmds);
        {
            let mut f = self.models.write().unwrap();
            for m in models {
                f.remove(&m);
            }
        }
        self.order.write().unwrap().retain(|x| x != module);
        self.never.write().unwrap().retain(|_, m| m != module);
        self.starts_in
            .write()
            .unwrap()
            .retain(|_, (m, _)| m != module);
        self.packages.write().unwrap().remove(module);
        self.refresh_lock_models();
    }

    /// Recompute which models need the write lock: those with a unique field, a sequence or
    /// an effect, and every model an effect may write.
    pub(crate) fn refresh_lock_models(&self) {
        let mut set = HashSet::new();
        for (name, meta) in self.models.read().unwrap().iter() {
            if meta.def.has_rules() {
                set.insert(name.clone());
            }
            for c in &meta.def.commands {
                for e in &c.effects {
                    set.insert(e.model().to_string());
                }
            }
        }
        *self.lock_models.write().unwrap() = set;
    }

    /// Replace the clock sequences and `$now` read (seconds since the epoch). For tests.
    pub fn set_clock(&self, clock: ClockFn) {
        *self.clock.0.write().unwrap() = clock;
        self.clock_replaced
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Replace the time zone settings (the database and the platform zone, D72). The server
    /// sets them from `OBOP_ZONE` at start; tests swap in a fixture database.
    pub fn set_zones(&self, zones: obop_values::Zones) {
        *self.zones.write().unwrap() = Arc::new(zones);
    }

    /// The time zone settings in force.
    pub fn zones(&self) -> Arc<obop_values::Zones> {
        self.zones.read().unwrap().clone()
    }

    /// Set the instance currency (D95): a code of the ISO 4217 list, the one a field that holds a
    /// currency checks too (U5). The server sets it from `OBOP_CURRENCY` at start.
    pub fn set_currency(&self, code: &str) -> Result<(), String> {
        if !obop_registry::limits::is_currency_code(code) {
            return Err(format!(
                "the currency {code:?} is not a currency code of ISO 4217, such as EUR or SEK"
            ));
        }
        *self.currency.write().unwrap() = code.to_string();
        Ok(())
    }

    /// The instance currency (D95): what `set_currency` set, else [`DEFAULT_CURRENCY`].
    pub fn currency(&self) -> String {
        let c = self.currency.read().unwrap();
        if c.is_empty() {
            DEFAULT_CURRENCY.to_string()
        } else {
            c.clone()
        }
    }

    /// Refuse the command `id` of `module` for every caller with `reason` (a trip is never
    /// deleted), and say so in the metadata: `can_delete`, `can_update` or `can_create` is then
    /// false for everyone (D95), so the interface offers nothing the server refuses. Added like
    /// `add_guard`, after the guards already on the command; removed with the module.
    pub fn refuse_always(&self, module: &str, id: &str, reason: &'static str) {
        self.add_guard(module, id, true, Box::new(move |_, _| Err(reason.into())));
        self.never
            .write()
            .unwrap()
            .insert(id.to_string(), module.to_string());
    }

    /// The ids of the commands that a module refuses for every caller (`refuse_always`), and the
    /// bulk commands that only run the guards of single commands that are all refused: a
    /// `bulk_delete` of a model whose `delete` is refused, and a `bulk_upsert` of a model whose
    /// `create` and `update` both are (D103, the same rule as `can_bulk_delete` and
    /// `can_bulk_upsert` of the metadata). They are on the command line, in REST and in MCP, where
    /// the refusal is the answer, and the metadata and the OpenAPI document leave them out (D95).
    /// The test kit of a customer build reads it to tell that omission from a command that is
    /// missing.
    pub fn refused_for_everyone(&self) -> std::collections::BTreeSet<String> {
        // The same order of the two locks as `commands_outside_meta`.
        let cmds = self.commands.read().unwrap();
        let never = self.never.read().unwrap();
        let mut out: std::collections::BTreeSet<String> = never.keys().cloned().collect();
        let refused =
            |model: &str, command: &str| never.contains_key(&format!("{model}.{command}"));
        for id in cmds.keys() {
            let hidden = match id.rsplit_once('.') {
                Some((model, "bulk_delete")) => refused(model, "delete"),
                Some((model, "bulk_upsert")) => {
                    refused(model, "create") && refused(model, "update")
                }
                _ => false,
            };
            if hidden {
                out.insert(id.clone());
            }
        }
        out
    }

    /// Say that the transition `id` of `module`, which declares no `from`, can start only in
    /// `states`, because a guard of its own refuses it elsewhere (a driver discards a trip that is
    /// recording, ended or rejected, never a confirmed one). The guard still decides; this only
    /// tells `meta`, so that `one_way` does not count the action as a way out of the other states
    /// (U76). Removed with the module.
    pub fn starts_only_in(&self, module: &str, id: &str, states: &[&str]) {
        self.starts_in.write().unwrap().insert(
            id.to_string(),
            (
                module.to_string(),
                states.iter().map(|s| (*s).to_string()).collect(),
            ),
        );
    }

    /// Every permission group the registered models, fields and commands refer to (the
    /// administrator group included, `*` excluded), sorted. These are the groups an account can
    /// be given (D69); a module installed later adds its own.
    pub fn known_groups(&self) -> Vec<String> {
        self.sync();
        let mut g: std::collections::BTreeSet<String> = [ADMIN_GROUP.to_string()].into();
        for m in self.models.read().unwrap().values() {
            let d = &m.def;
            let from_model = [d.read_group, d.write_group]
                .into_iter()
                .chain(d.fields.iter().map(|f| f.permission_group))
                .chain(d.commands.iter().map(|c| c.permission_group))
                .chain(d.access.iter().flat_map(|a| a.see_all.iter().copied()));
            g.extend(from_model.filter(|x| *x != ANY_GROUP).map(String::from));
        }
        g.into_iter().collect()
    }

    /// Whether an action effect of a package may write `model`: it is registered and has the
    /// generated `create` and `update`. A model with hand-registered commands only (the branding,
    /// the single sign-on provider, the settings, the logs) is changed by those commands alone, so
    /// no effect may reach it (the install gate asks this; the engine refuses it again when the
    /// effect runs).
    pub fn effects_may_write(&self, model: &str) -> bool {
        self.models
            .read()
            .unwrap()
            .get(model)
            .is_some_and(|m| m.generated_writes)
    }

    /// Say that `def` belongs to a module that is compiled in and switched off (D98 C3): its data
    /// stays where it is, and the model's indexes are not orphans, so `obop storage
    /// prune-indexes` does not offer its unique indexes and `obop storage index prune` does not
    /// offer its declared and automatic ones (D78). Nothing else about the model is registered.
    pub fn keep_indexes_of(&self, def: &obop_registry::ModelDef) {
        self.kept_indexes
            .write()
            .unwrap()
            .extend(engine::seq::index_names(def));
        self.kept_desired.write().unwrap().extend(
            indexes::desired([def])
                .into_iter()
                // The system index of the whole table is no model's.
                .filter(|d| d.spec.model.is_some()),
        );
    }

    /// The declared and automatic indexes (D78) of the models of switched-off modules
    /// ([`Dispatcher::keep_indexes_of`]). Nothing builds them while the module is off; the prune
    /// and the report of indexes read them so as not to call them orphans.
    pub fn kept_desired_indexes(&self) -> Vec<obop_storage::DesiredIndex> {
        self.kept_desired.read().unwrap().clone()
    }

    /// The unique indexes of `backend` (`obop_uq_...`) that no registered model declares: left
    /// by an uninstalled module or a removed rule (docs/ISSUES.md K41, D78). They keep enforcing
    /// and their violations come out as raw storage text. Only read here; `obop storage
    /// prune-indexes` lists them and drops them when an operator asks. The indexes of a module
    /// that is switched off ([`Dispatcher::keep_indexes_of`]) are not listed.
    pub fn orphaned_unique_indexes(
        &self,
        backend: &dyn obop_storage::Backend,
    ) -> Result<Vec<String>, String> {
        let want: HashSet<String> = self
            .models
            .read()
            .unwrap()
            .values()
            .flat_map(|m| engine::seq::index_names(&m.def))
            .collect();
        let kept = self.kept_indexes.read().unwrap();
        Ok(backend
            .unique_indexes()?
            .into_iter()
            .filter(|n| !want.contains(n) && !kept.contains(n))
            .collect())
    }

    /// The indexes the registered models want (D78): the automatic and the declared ones, and
    /// the system index of the whole table. Pure; what builds them is `obop-ops` and the CLI.
    pub fn desired_indexes(&self) -> Vec<obop_storage::DesiredIndex> {
        let g = self.models.read().unwrap();
        indexes::desired(g.values().map(|m| &*m.def))
    }

    /// The names of the models that have a command registered right now, sorted. The installer
    /// takes them when it starts: every model that exists before any package is registered is a
    /// built-in one, and no package may declare its name.
    pub fn model_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.models.read().unwrap().keys().cloned().collect();
        names.sort();
        names
    }

    /// The ids of the modules that hold anything right now, sorted: a command, and also only an
    /// observer, a guard, a public entry or a command refused for everyone (K58), since an
    /// uninstall under the id would remove those too. The installer takes them when it starts,
    /// beside [`Dispatcher::model_names`]: every module that exists before any package is
    /// registered is the program's, and no package may take its id (a package called `sie` would
    /// be unregistered together with the commands of the module `sie`). It asks again when it
    /// registers a package, for a module that something else registered since.
    pub fn module_ids(&self) -> Vec<String> {
        let mut ids: std::collections::BTreeSet<String> =
            self.order.read().unwrap().iter().cloned().collect();
        ids.extend(
            self.observers
                .read()
                .unwrap()
                .iter()
                .map(|(m, _)| m.clone()),
        );
        ids.extend(
            self.guards
                .read()
                .unwrap()
                .values()
                .map(|g| g.module.clone()),
        );
        ids.extend(self.public.read().unwrap().values().map(|(m, _)| m.clone()));
        ids.extend(self.never.read().unwrap().values().cloned());
        ids.into_iter().collect()
    }

    /// The id of the module that registered `model` (the last one to register a command of it),
    /// or `None` when no module has. The installer asks it before it registers a package: a
    /// package may not take a model of another module, whichever route registers it.
    pub fn model_owner(&self, model: &str) -> Option<String> {
        self.models
            .read()
            .unwrap()
            .get(model)
            .map(|m| m.module.clone())
    }

    /// Keep `names` for route trees (D102 R1): no package may declare a model of that name from
    /// now on, as the model route `/api/{model}/{command}` would never be reached for it. The
    /// installer asks [`Dispatcher::model_name_reserved`].
    pub fn reserve_model_names(&self, names: &[String]) {
        self.reserved_names
            .write()
            .unwrap()
            .extend(names.iter().cloned());
    }

    /// Whether a route tree holds `name` (see [`Dispatcher::reserve_model_names`]).
    pub fn model_name_reserved(&self, name: &str) -> bool {
        self.reserved_names.read().unwrap().contains(name)
    }

    /// Add routes that an upstream service can answer (D102 R3). Declared by the build, in every
    /// process that has the build (the server and the command line alike).
    pub fn add_route_targets(&self, targets: Vec<route_owner::RouteTarget>) {
        let mut all = self.route_targets.write().unwrap();
        for t in targets {
            all.retain(|x| x.id != t.id);
            all.push(t);
        }
    }

    /// The list of [`Dispatcher::route_targets`], shared with a handler that reads it later than
    /// it is bound (the handlers of `route_owner` are bound before a build declares its trees).
    pub fn route_target_cell(&self) -> Arc<std::sync::RwLock<Vec<route_owner::RouteTarget>>> {
        self.route_targets.clone()
    }

    /// Add the routes of a tree for `route_owner.status` (D102 R5), replacing those of the same id.
    /// Declared by the build in every process that has it, as the targets are.
    pub fn add_route_facts(&self, facts: Vec<route_owner::RouteFacts>) {
        let mut all = self.route_facts.write().unwrap();
        for f in facts {
            all.retain(|x| x.id != f.id);
            all.push(f);
        }
    }

    /// The list of [`Dispatcher::route_facts`], shared with a handler bound before a build
    /// declares its trees.
    pub fn route_facts_cell(&self) -> Arc<std::sync::RwLock<Vec<route_owner::RouteFacts>>> {
        self.route_facts.clone()
    }

    /// Every route of every declared tree, in the order they were declared.
    pub fn route_facts(&self) -> Vec<route_owner::RouteFacts> {
        self.route_facts.read().unwrap().clone()
    }

    /// The routes that an upstream service can answer, in the order they were declared.
    pub fn route_targets(&self) -> Vec<route_owner::RouteTarget> {
        self.route_targets.read().unwrap().clone()
    }

    /// What a route needs to know about the command `id`; `None` when no such command is
    /// registered.
    pub fn command_facts(&self, id: &str) -> Option<CommandFacts> {
        self.sync();
        let c = self.commands.read().unwrap().get(id).cloned()?;
        let blob_fields = self
            .models
            .read()
            .unwrap()
            .get(c.model)
            .map(|m| {
                let mut v: Vec<String> = m
                    .fields
                    .iter()
                    .filter(|f| f.kind.is_blob())
                    .map(|f| f.name.to_string())
                    .collect();
                v.sort();
                v
            })
            .unwrap_or_default();
        let output_fields = self.models.read().unwrap().get(c.model).map(|m| {
            let mut v: Vec<String> = m
                .fields
                .iter()
                .map(|f| f.name.to_string())
                .chain(std::iter::once("id".to_string()))
                .chain(obop_registry::SYSTEM_FIELDS.iter().map(|s| s.to_string()))
                .collect();
            v.sort();
            v.dedup();
            v
        });
        Some(CommandFacts {
            id: c.id.clone(),
            model: c.model,
            permission_group: c.permission_group,
            rest: on_surface(c.surfaces, Surface::Rest),
            needs_approval: c.needs_approval,
            writes: c.writes,
            lists: id.ends_with(".list") || id.ends_with(".search"),
            envelope: c.envelope && id.ends_with(".search"),
            report: c.envelope && !id.ends_with(".search"),
            output_fields,
            blob_fields,
            document: c.document,
        })
    }

    /// Whether any command of `model` is registered.
    pub fn has_model(&self, model: &str) -> bool {
        self.commands
            .read()
            .unwrap()
            .values()
            .any(|c| c.model == model)
    }

    /// Command ids the principal may call on `surface`: what MCP `tools/list` and CLI help show.
    /// A command of group `*` that the kind of token can never use is left out (L17).
    pub fn visible(&self, surface: Surface, p: &Principal) -> Vec<String> {
        let cmds = self.commands.read().unwrap();
        let mut v: Vec<_> = cmds
            .iter()
            .filter(|(id, c)| {
                on_surface(c.surfaces, surface)
                    && c.permits(p)
                    && (!c.is_person_only() || p.is_person())
                    && devices::usable(id, p)
            })
            .map(|(id, _)| id.clone())
            .collect();
        v.sort();
        v
    }

    pub fn call(
        &self,
        surface: Surface,
        p: &Principal,
        vault: &mut Vault,
        id: &str,
        input: &Value,
    ) -> Result<Response, CallError> {
        self.call_with(surface, p, vault, id, input, false)
    }

    /// As [`Dispatcher::call`], for an agent principal whose caller wants a proposal whatever the
    /// command says (D110: the in-app agent at the autonomy levels where every write waits for a
    /// person): the call goes through the same checks, guards and screens as `call`, and instead of
    /// running it stores a plan for the approvals inbox (D97) and answers
    /// [`CallError::ApprovalRequired`]. A principal that is not an agent is refused, so a
    /// person's call can never be turned into a proposal nobody could decide.
    pub fn call_proposing(
        &self,
        surface: Surface,
        p: &Principal,
        vault: &mut Vault,
        id: &str,
        input: &Value,
    ) -> Result<Response, CallError> {
        if p.kind != PrincipalKind::Agent {
            return Err(CallError::Forbidden(id.into()));
        }
        self.call_with(surface, p, vault, id, input, true)
    }

    fn call_with(
        &self,
        surface: Surface,
        p: &Principal,
        vault: &mut Vault,
        id: &str,
        input: &Value,
        force_proposal: bool,
    ) -> Result<Response, CallError> {
        self.sync();
        let c = self
            .commands
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| CallError::UnknownCommand(id.into()))?;
        if !on_surface(c.surfaces, surface) {
            return Err(CallError::NotOnSurface(id.into()));
        }
        // Only a person decides (D97): to anyone else these commands do not exist.
        if c.is_person_only() && !p.is_person() {
            return Err(CallError::UnknownCommand(id.into()));
        }
        // Same answer for "no such group" and "scope too narrow": do not leak which. A command a
        // mobile app's token is refused whatever its groups is answered the same (L20).
        if !p.allows(c.permission_group) || devices::refused(id, p) {
            return Err(CallError::Forbidden(id.into()));
        }
        // A read-only model is written by its publisher, not by the person who holds the group
        // only by being an administrator (D103, P2). The caller may know the model: it holds the
        // command's group, so the refusal can say why.
        if let Some(why) = c.read_only_refusal(p) {
            return Err(CallError::Handler(why));
        }
        // The plans (D97): run here, never proposed, never a plan themselves.
        if c.native {
            return self.plan_call(p, vault, id, input);
        }
        // The fields an agent sent in clear although it is shown them masked count as changed in
        // this call, whatever their value (K63; `engine::frozen::sent_clear`).
        let clear = self.sent_in_clear(&c, p, vault, input);
        let _clear = engine::frozen::ClearScope::enter(clear.clone());
        if let Some(field) = self.token_into_clear(&c, p, vault, input) {
            return Err(refusal(
                format!(
                    "{field} is shown to agents in clear, so a mask token cannot be written into \
                     it: send the value itself, or write the token into a field that is masked \
                     for agents"
                ),
                input,
            ));
        }
        let mut input = self.restore(p, vault, input)?;
        if let Value::Map(m) = &mut input {
            // The caller is set by the dispatcher and by guards, never by a client.
            m.remove("_caller");
            m.retain(|k, _| !k.starts_with(query::ACTOR_PREFIX));
        }
        let guard = self.guards.read().unwrap().get(id).cloned();
        let needs_lock = guard.as_ref().is_some_and(|g| g.serialize)
            || (c.writes && self.lock_models.read().unwrap().contains(c.model));
        let _txn = match needs_lock {
            true => Some(self.txn_guard()?),
            false => None,
        };
        let mut guard_approval = false;
        let mut pre = Vec::new();
        if let Some(g) = &guard {
            let v = (g.guard)(p, &input).map_err(|m| refusal(m, &input))?;
            guard_approval = v.approval;
            pre = v.pre;
            if let Some(i) = v.input {
                input = i;
            }
        }
        self.run_screen(id, p, &mut input)?;
        // Approval exists for a person to decide on what an agent proposed. Nobody could approve
        // for a service, so a command that needs it is refused outright (D102 Decision 9).
        if (c.needs_approval || guard_approval) && p.kind == PrincipalKind::Service {
            return Err(CallError::Forbidden(id.into()));
        }
        if (c.needs_approval || guard_approval || force_proposal) && p.kind == PrincipalKind::Agent
        {
            // A call that mixes what cannot be stored as a whole gets no plan: the plan would
            // be refused when a person approves it, and spent by that. The agent hears it now.
            if let Some(why) = self.mixed(&c, p, &input, &pre) {
                return Err(refusal(why, &input));
            }
            // Dry-run: keep the restored input, hand back a plan id (D18, D42). The count of an
            // agent's waiting plans and the new one are one step (D97), under the lock.
            let _cap = match &_txn {
                Some(_) => None,
                None => Some(self.txn_guard()?),
            };
            let plan_id = uuid::Uuid::now_v7().to_string();
            self.propose(
                &plan_id,
                &Pending {
                    principal: p.clone(),
                    id: id.into(),
                    input,
                    clear,
                },
            )?;
            return Err(CallError::ApprovalRequired { plan_id });
        }
        self.run(&c, p, vault, input, pre)
    }

    /// A human approves a proposed plan (`POST /api/approve/{plan_id}`). The command runs with the
    /// proposing agent's own permissions (still checked) and the approver must hold the command's
    /// group too, and be able to read the record (D97). It answers as it always has: a plan that
    /// is not there is not found, also when it was decided before (`plan.approve` says by whom).
    pub fn approve(
        &self,
        approver: &Principal,
        vault: &mut Vault,
        plan_id: &str,
    ) -> Result<Response, CallError> {
        self.decide(approver, vault, plan_id, None, true)
    }

    /// Put an approved plan back after the store refused its run before anything changed. Tried
    /// for two seconds by the clock (each try may wait for a connection). If it cannot be put
    /// back the proposal is lost, and the answer says so: the request counts as one that did
    /// something that cannot be taken back (so it is a partial 503), and the security log has an
    /// entry that names the plan, so that the agent can be asked to propose again.
    fn put_plan_back(&self, approver: &Principal, plan_id: &str, plan: &Pending) -> bool {
        use obop_storage::fault;
        let started = std::time::Instant::now();
        loop {
            let put = fault::bookkeeping(|| self.plans.put(self.shared.get(), plan_id, plan));
            if put.is_ok() {
                return true;
            }
            if started.elapsed() >= std::time::Duration::from_secs(2) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        fault::external_change();
        fault::mark_partial();
        if let Some(s) = self.shared.get() {
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let what = format!(
                "the approved plan {plan_id} ({}) could not be put back after the store refused its run: the proposal is lost, ask for it again",
                plan.id
            );
            // Under the same pressure that lost the plan the log is often refused too: then the
            // line on stderr is the only trace that names it.
            if let Err(e) = audit::try_record_event(
                &*s.backend,
                at,
                &plan.principal.id,
                "plan_lost",
                &approver.id,
                &what,
            ) {
                eprintln!("{what} (and the security log was refused too: {e})");
            }
        }
        false
    }

    /// Run the handler of a command through its wrapper, if one was installed (`around`). Every
    /// route that runs an action goes through here: the call itself, the transition an `update`
    /// of a governed field implies, and an approved plan. A route that called the handler
    /// directly would skip what the wrapper does (returning money, giving units back).
    fn invoke(&self, c: &Registered, p: &Principal, input: &Value) -> Result<Value, String> {
        let wrapper = self.around.read().unwrap().get(&c.id).cloned();
        match wrapper {
            Some(w) => w(p, input, &|i| (c.handler)(i)),
            None => (c.handler)(input),
        }
    }

    /// The actions an `update` of a governed field implies (D48), each ready to run as a call
    /// of the action runs it. The fields that go to an action leave `input`, the input of the
    /// update.
    fn steps_of(
        &self,
        c: &Registered,
        p: &Principal,
        input: &mut Value,
        pre: Vec<Pre>,
    ) -> Vec<engine::implied::Step> {
        let mut steps = Vec::with_capacity(pre.len());
        for step in pre {
            let action = self.commands.read().unwrap().get(&step.command).cloned();
            let Some(action) = action else { continue };
            let mut i = step.input;
            // The fields the action needs (D95) travel with it and are written by it; the
            // governed field is set by it, and the update would only repeat the write.
            if let (Value::Map(of_update), Value::Map(of_action)) = (&mut *input, &i) {
                of_update.remove(step.field);
                for k in of_action.keys().filter(|k| *k != "id") {
                    of_update.remove(k.as_str());
                }
            }
            if let Value::Map(m) = &mut i {
                m.insert("_caller".into(), Value::text(&p.id));
                if action.actor {
                    Actor::of(p).stamp(m);
                }
            }
            // Through the action's own wrapper, like a call of the action (`invoke`): a drag of
            // an order to "refunded" must return the money exactly as the refund action does.
            let wrapper = self.around.read().unwrap().get(&action.id).cloned();
            let who = p.clone();
            steps.push(engine::implied::Step {
                command: action.id.clone(),
                field: step.field.to_string(),
                // Generic all the way: the generated `update`, the generic handler of the
                // action, and no wrapper around it.
                joins: c.generated
                    && action.generated
                    && action.transition.is_some()
                    && wrapper.is_none(),
                run: Box::new(move || match &wrapper {
                    Some(w) => w(&who, &i, &|x| (action.handler)(x)),
                    None => (action.handler)(&i),
                }),
            });
        }
        steps
    }

    /// Handlers that need to know who is calling (audit trails) read `_caller`. The dispatcher
    /// sets it after discarding anything a client sent under that name.
    fn stamp_caller(c: &Registered, p: &Principal, input: &mut Value) {
        if let Value::Map(m) = input {
            m.insert("_caller".into(), Value::text(&p.id));
            if c.actor {
                Actor::of(p).stamp(m);
            }
        }
    }

    /// Why the run of this `update` would refuse the call for what it puts together, asked
    /// without running anything: a move through an `update` that a module wrote by hand
    /// (`implied::by_hand`), or an action that is run by itself together with an edit or with
    /// another move (`implied::not_mixed`). For the second the generated `update` is asked
    /// (`implied::ask`). It answers by the fields that were sent, not by their values: this is
    /// asked for an agent, ahead of the wrapper of the update, and the answer must not tell
    /// whether a value equals the stored one.
    fn mixed(&self, c: &Registered, p: &Principal, input: &Value, pre: &[Pre]) -> Option<String> {
        if pre.is_empty() {
            return None;
        }
        let mut input = input.clone();
        let steps = self.steps_of(c, p, &mut input, pre.to_vec());
        if !c.generated {
            return engine::implied::by_hand(&c.id, &steps);
        }
        // Only the generated `update` can be asked: it stops before it writes.
        let update = c.id.strip_prefix(c.model) == Some(".update");
        if !update || steps.iter().all(|s| s.joins) {
            return None;
        }
        Self::stamp_caller(c, p, &mut input);
        // Not through the wrapper of the update: only the generated handler is asked.
        engine::implied::ask(steps, || (c.handler)(&input))
    }

    /// For `bulk_upsert` and `bulk_delete`: the guards of the model's `create`, `update` and
    /// `delete`, the caller, and which of those commands the bulk path cannot stand in for (a
    /// wrapper, a screen or a handler of the module's own), for the length of the call
    /// (`engine::replay`).
    fn replay_scope(&self, c: &Registered, p: &Principal) -> Option<engine::replay::Scope> {
        if !c.generated || !(c.id.ends_with(".bulk_upsert") || c.id.ends_with(".bulk_delete")) {
            return None;
        }
        let mut guards = HashMap::new();
        let mut wrapped = Vec::new();
        for cmd in ["create", "update", "delete"] {
            let id = format!("{}.{cmd}", c.model);
            if let Some(g) = self.guards.read().unwrap().get(&id) {
                guards.insert(cmd, g.clone());
            }
            let own = self
                .commands
                .read()
                .unwrap()
                .get(&id)
                .is_some_and(|r| !r.generated);
            if own
                || self.around.read().unwrap().contains_key(&id)
                || self.screens.read().unwrap().contains_key(&id)
            {
                wrapped.push(cmd);
            }
        }
        Some(engine::replay::enter(engine::replay::Replay {
            principal: p.clone(),
            guards,
            wrapped,
        }))
    }

    fn run(
        &self,
        c: &Registered,
        p: &Principal,
        vault: &mut Vault,
        input: Value,
        pre: Vec<Pre>,
    ) -> Result<Response, CallError> {
        let mut input = input;
        // The actions an `update` of a governed field implies (D48). They do not run here, ahead
        // of the update: the handler of the update runs them in its own unit of work, after the
        // other fields of the call are checked and written, so the edits and the move are stored
        // together or not at all (`engine::implied`).
        // A refusal is read against everything the caller sent, also the fields that go to an
        // action below and so leave the input of the update.
        let asked = (!pre.is_empty()).then(|| input.clone());
        let steps = self.steps_of(c, p, &mut input, pre);
        // An `update` whose handler a module wrote by hand knows nothing of the actions and
        // writes the store itself, so nothing can share a unit with it, and whichever of the
        // two ran first would stay stored when the other refused. Such an update takes no
        // move: the caller calls the action.
        if !c.generated
            && let Some(why) = engine::implied::by_hand(&c.id, &steps)
        {
            return Err(refusal(why, asked.as_ref().unwrap_or(&input)));
        }
        // One scope per run of a command, also when it implies nothing: a command that a wrapper
        // calls through the dispatcher must not see the actions or the unit of the call around it.
        let _scope = engine::implied::open(steps);
        // A bulk write runs the guards of the single commands for each of its rows (D103).
        let _replay = self.replay_scope(c, p);
        Self::stamp_caller(c, p, &mut input);
        let sent = asked.as_ref().unwrap_or(&input);
        let out = self.invoke(c, p, &input).map_err(|m| refusal(m, sent))?;
        // The generated `update` has taken the actions and run them. Should a wrapper around it
        // have answered without calling it, the move it was asked for still happens.
        for step in engine::implied::take_steps() {
            (step.run)().map_err(|m| refusal(m, sent))?;
        }
        let observers: Vec<Arc<Observer>> = self
            .observers
            .read()
            .unwrap()
            .iter()
            .map(|(_, o)| o.clone())
            .collect();
        if !observers.is_empty() {
            // Never a secret or a value shown once: an observer may forward what it sees (U46).
            let fields = self
                .models
                .read()
                .unwrap()
                .get(c.model)
                .map(|m| m.fields.clone())
                .unwrap_or_default();
            let (seen_in, seen_out) = observe::for_observers(&c.id, &fields, &input, &out);
            for o in observers {
                o(&c.id, p, &seen_in, &seen_out);
            }
        }
        let mut denied = Vec::new();
        let value = match out {
            // `search`: shape the rows, keep the envelope.
            Value::Map(mut m) if c.envelope => {
                if let Some(rows) = m.remove("rows") {
                    m.insert(
                        "rows".into(),
                        self.shape(c.model, p, vault, rows, &mut denied),
                    );
                }
                Value::Map(m)
            }
            // A document is opaque text and a status: the output gate has no field to look at, and
            // the command's own group already decided who may call it. An agent is shaped as
            // always.
            //
            // A map whose keys are only the document's own is left whole, valid or not: a route
            // that finds it wrong refuses it and logs the rule it breaks (a header, a content
            // type, a line break). Shaped away, the route would see an empty map and could name
            // only "`status` is missing". A map with any other key is shaped like any answer.
            out if c.document
                && p.kind != PrincipalKind::Agent
                && document::looks_like_document(&out) =>
            {
                out
            }
            out => self.shape(c.model, p, vault, out, &mut denied),
        };
        // A list shapes every row; name each withheld field once.
        let mut seen = HashSet::new();
        denied.retain(|d| seen.insert(d.clone()));
        Ok(Response { value, denied })
    }

    /// `model.field` for every field of the input of a writing command that the caller is shown
    /// masked or not at all (D40) and sent as anything but a token of its vault: a value in clear,
    /// which may be a guess of the stored one (K63). Empty for a person, who sees every value.
    fn sent_in_clear(
        &self,
        c: &Registered,
        p: &Principal,
        vault: &Vault,
        input: &Value,
    ) -> Vec<String> {
        let (true, PrincipalKind::Agent, Value::Map(m)) = (c.writes, p.kind, input) else {
            return Vec::new();
        };
        let models = self.models.read().unwrap();
        let Some(meta) = models.get(c.model) else {
            return Vec::new();
        };
        let hidden = |k: &str| {
            meta.fields.iter().find(|f| f.name == k).is_some_and(|f| {
                let class = f.class.unwrap_or(obop_types::DataClass::Secret);
                !matches!(mode_for(p.kind, class, f.personal_data), MaskMode::Allow)
            })
        };
        let scan = |row: &BTreeMap<String, Value>| -> Vec<String> {
            row.iter()
                .filter(|(k, v)| {
                    let token = matches!(v, Value::Text(t) if vault.restore(t, |_| true).is_ok());
                    hidden(k) && !token
                })
                .map(|(k, _)| format!("{}.{k}", c.model))
                .collect()
        };
        let mut out = scan(m);
        let mut add = |k: String| {
            if !out.contains(&k) {
                out.push(k);
            }
        };
        // The rows of a bulk write are the records: a masked field sent in clear in any row counts
        // as changed in the call, so a right guess is not told from a wrong one (K63, D103).
        if c.id.ends_with(".bulk_create") || c.id.ends_with(".bulk_upsert") {
            if let Some(Value::List(rows)) = m.get("rows") {
                for r in rows {
                    if let Value::Map(r) = r {
                        scan(r).into_iter().for_each(&mut add);
                    }
                }
            }
            // The same for `csv`: a cell is never a token the vault restores (only a whole input
            // value is), so a filled cell of a masked column is a value sent in clear. A file
            // that does not parse is refused by the command itself.
            if let Some(Value::Text(t)) = m.get("csv")
                && let Ok(table) = crate::csv::parse(t.as_bytes(), crate::csv::MAX_ROWS)
            {
                for (i, h) in table.headers.iter().enumerate() {
                    let filled = table
                        .rows
                        .iter()
                        .any(|r| r.get(i).is_some_and(|v| !v.is_empty()));
                    if filled && hidden(h) {
                        add(format!("{}.{h}", c.model));
                    }
                }
            }
        }
        out
    }

    /// O37: the first field of a writing command's input that an agent is shown in clear and that
    /// it sent a mask token of its vault for, as `model.field`. Restoring that token would store the
    /// value the token hides where the agent (and everyone who reads the field) reads it in clear,
    /// so the call is refused instead. A token in a field the agent is shown masked or not at all
    /// is restored as before (D40: an agent copies personal data without seeing it). Checked: the
    /// top-level fields of the command's model and the fields of each row of `bulk_create`.
    fn token_into_clear(
        &self,
        c: &Registered,
        p: &Principal,
        vault: &Vault,
        input: &Value,
    ) -> Option<String> {
        let (true, PrincipalKind::Agent, Value::Map(m)) = (c.writes, p.kind, input) else {
            return None;
        };
        let models = self.models.read().unwrap();
        let meta = models.get(c.model)?;
        let is_token = |v: &Value| match v {
            Value::Text(t) => vault.restore(t, |_| true).is_ok(),
            Value::List(l) => l
                .iter()
                .any(|x| matches!(x, Value::Text(t) if vault.restore(t, |_| true).is_ok())),
            _ => false,
        };
        let check = |row: &BTreeMap<String, Value>| {
            row.iter().find_map(|(k, v)| {
                let f = meta.fields.iter().find(|f| f.name == k.as_str())?;
                let class = f.class.unwrap_or(obop_types::DataClass::Secret);
                let clear = matches!(mode_for(p.kind, class, f.personal_data), MaskMode::Allow);
                (clear && is_token(v)).then(|| format!("{}.{k}", c.model))
            })
        };
        if let Some(hit) = check(m) {
            return Some(hit);
        }
        match m.get("rows") {
            Some(Value::List(rows))
                if c.id.ends_with(".bulk_create") || c.id.ends_with(".bulk_upsert") =>
            {
                rows.iter().find_map(|r| match r {
                    Value::Map(r) => check(r),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    /// Replace tokens in input text with the values they stand for, if the principal could read
    /// the record they came from (D10).
    fn restore(&self, p: &Principal, vault: &Vault, v: &Value) -> Result<Value, CallError> {
        Ok(match v {
            Value::Text(t) => match vault.restore_typed(t, |_| p.allows_any_read()) {
                Ok(Restored::Text(real)) => Value::Text(real.into()),
                Ok(Restored::Json(real)) => Value::from_json(&real),
                Err(RestoreError::UnknownToken(_)) => v.clone(), // ordinary text
                Err(e) => return Err(CallError::Restore(e)),
            },
            Value::List(l) => Value::List(
                l.iter()
                    .map(|x| self.restore(p, vault, x))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Map(m) => Value::Map(
                m.iter()
                    .map(|(k, x)| Ok((k.clone(), self.restore(p, vault, x)?)))
                    .collect::<Result<_, CallError>>()?,
            ),
            other => other.clone(),
        })
    }

    fn shape(
        &self,
        model: &str,
        p: &Principal,
        vault: &mut Vault,
        out: Value,
        denied: &mut Vec<String>,
    ) -> Value {
        match out {
            Value::List(items) => Value::List(
                items
                    .into_iter()
                    .map(|i| self.shape(model, p, vault, i, denied))
                    .collect(),
            ),
            Value::Map(m) => {
                let record = match m.get("id") {
                    Some(Value::Text(id)) => format!("{model}:{id}"),
                    Some(Value::Int(id)) => format!("{model}:{id}"),
                    _ => model.to_string(),
                };
                let mut shaped = BTreeMap::new();
                let defs = self
                    .models
                    .read()
                    .unwrap()
                    .get(model)
                    .map(|m| m.fields.clone());
                for (k, v) in m {
                    let Some(def) = defs.as_ref().and_then(|f| f.iter().find(|f| f.name == k))
                    else {
                        // Unclassified output is withheld: the gate guarantees declared fields only.
                        // A key with the name of a system field (D75) on a model that has no
                        // definition for it is what a field of that name left behind in records
                        // written before the model dropped it (`connection.created_at`): it is
                        // withheld too, but nobody was denied it, so it is not reported as denied.
                        // An empty value is what a `rename_field` or `drop_field` step leaves under
                        // the old name (`manufacturing_order.reference`): nothing is withheld, so
                        // it is not reported as denied either.
                        if k != "id" {
                            if !obop_registry::is_system_name(&k) && !matches!(v, Value::Null) {
                                denied.push(format!("{model}.{k}"));
                            }
                            continue;
                        }
                        shaped.insert(k, v);
                        continue;
                    };
                    if !p.allows(def.permission_group) {
                        denied.push(format!("{model}.{k}"));
                        continue;
                    }
                    let class = def.class.unwrap_or(obop_types::DataClass::Secret);
                    match mode_for(p.kind, class, def.personal_data) {
                        MaskMode::Allow => {
                            shaped.insert(k, v);
                        }
                        MaskMode::Mask => {
                            // A null is not a secret and stays null; a value that is not text
                            // gets a token that restores to the same typed value (O39).
                            let masked = match &v {
                                Value::Null => Value::Null,
                                Value::Text(t) => Value::Text(vault.mask(&label(&k), &record, t)),
                                other => Value::Text(vault.mask_json(
                                    &label(&k),
                                    &record,
                                    &other.to_json(),
                                )),
                            };
                            shaped.insert(k, masked);
                        }
                        MaskMode::Redact => {
                            shaped.insert(k, Value::text("[redacted]"));
                        }
                        MaskMode::Deny => denied.push(format!("{model}.{k}")),
                    }
                }
                Value::Map(shaped)
            }
            other => other,
        }
    }
}

impl Principal {
    /// Placeholder for record-level read checks until `obop-security` exists: any principal that
    /// holds at least one group may restore tokens it was shown.
    fn allows_any_read(&self) -> bool {
        !self.groups.is_empty()
    }
}

fn label(field: &str) -> String {
    field.to_uppercase()
}

fn on_surface(s: obop_registry::Surfaces, surface: Surface) -> bool {
    match surface {
        Surface::Rest => s.rest,
        Surface::Mcp => s.mcp,
        Surface::Cli => s.cli,
    }
}

/// Surface naming adapters. All three map to the same command id, so a call is the same call.
/// Identity provider for the network surfaces (D33). Implemented by `obop-auth`.
pub trait Authenticator: Send + Sync {
    /// Resolve a bearer token to a principal; `None` for unknown, expired or revoked tokens.
    fn resolve(&self, token: &str) -> Option<Principal>;
    /// Exchange credentials for a session token. Refuses a user who has two-factor sign-in on:
    /// use `login_step` and `login_mfa` for those.
    fn login(&self, username: &str, password: &str) -> Result<String, String>;
    /// First sign-in step: a session, or the demand for a second factor (D53).
    fn login_step(&self, username: &str, password: &str) -> Result<LoginOutcome, String> {
        self.login(username, password)
            .map(|token| LoginOutcome::Session {
                token,
                mfa_enrolment_required: false,
                password_change_required: false,
            })
    }
    /// Second sign-in step: a TOTP `code` or a `recovery_code` for the short-lived `mfa_token`.
    fn login_mfa(
        &self,
        _mfa_token: &str,
        _code: Option<&str>,
        _recovery_code: Option<&str>,
    ) -> Result<LoginOutcome, MfaError> {
        Err(MfaError::NotFound)
    }
    /// Two-factor management, for authenticators that support it.
    fn mfa(&self) -> Option<&dyn MfaApi> {
        None
    }
    /// Account administration (D69), for authenticators that support it.
    fn accounts(&self) -> Option<&dyn AccountsApi> {
        None
    }
    /// Service accounts and their keys (D102), for authenticators that support them.
    fn services(&self) -> Option<&dyn ServiceApi> {
        None
    }
    /// Whether `key` is the key of a service account, live or not: a lookup with no effect. The
    /// REST layer asks it for a token that is no person's or agent's, to answer 403 where a
    /// service key is at a door that is not for it and 401 where nothing is known.
    fn is_service_key(&self, _key: &str) -> bool {
        false
    }
    /// Turn a service key into the principal of its account, at a door that says what contract it
    /// serves (D102). `resolve` and `resolve_with_audience` never return a service principal, so
    /// a route that has not asked for one cannot be reached with a key. The default knows no
    /// service key.
    fn resolve_service(
        &self,
        _key: &str,
        _door: ServiceUse<'_>,
    ) -> Result<Principal, ServiceError> {
        Err(ServiceError::Unknown)
    }
    /// Passkeys (WebAuthn, D65), for authenticators that support them.
    fn passkeys(&self) -> Option<&dyn PasskeyApi> {
        None
    }
    /// Sign-in with an external identity provider (Microsoft Entra, D91, ratified by OR-38), for
    /// authenticators that support it.
    fn sso(&self) -> Option<&dyn SsoApi> {
        None
    }
    /// The first administrator of a new instance, made in the browser with a set-up code (D96,
    /// PROPOSED), for authenticators that support it. `None`: the set-up routes do not exist.
    fn setup(&self) -> Option<&dyn SetupApi> {
        None
    }
    /// Resolve a bearer token and say which audience (resource) it was issued for. Tokens from
    /// the OAuth flow (D64) carry one and work only there; every other token has none.
    fn resolve_with_audience(&self, token: &str) -> Option<(Principal, Option<String>)> {
        self.resolve(token).map(|p| (p, None))
    }
    /// What the OAuth authorization server needs from the identity provider (D64).
    fn oauth(&self) -> Option<&dyn OAuthTokens> {
        None
    }
    /// How many people's sign-in sessions are valid now (not revoked, not expired), for the
    /// metrics endpoint (D67); `None` when the authenticator does not keep them.
    fn active_session_count(&self) -> Option<u64> {
        None
    }
    /// A human issues a scoped token for an agent acting on their behalf (D18). Scopes must be
    /// groups the human holds.
    fn issue_agent_token(
        &self,
        owner: &Principal,
        scopes: &[String],
        label: &str,
    ) -> Result<String, String>;
    /// As `issue_agent_token`, from a caller that knows the permission groups the instance has
    /// registered (`Dispatcher::known_groups`): a person who holds the administrator group, and so
    /// every group, may also put a group of `registered` on the token that their account does not
    /// list by name (D69 amendment of 2026-11-14, PROPOSED). The token still lists concrete groups.
    /// An authenticator that does not know the rule answers as `issue_agent_token`.
    fn issue_agent_token_among(
        &self,
        owner: &Principal,
        scopes: &[String],
        label: &str,
        _registered: &[String],
    ) -> Result<String, String> {
        self.issue_agent_token(owner, scopes, label)
    }
    /// The agent tokens `owner` issued that still work, newest first; never a token itself.
    /// `None` when the authenticator keeps no such list.
    fn agent_tokens_of(&self, _owner: &Principal) -> Option<Vec<AgentTokenInfo>> {
        None
    }
    /// End one agent token of `owner` by its id. False when there is no such token of theirs.
    fn revoke_agent_token(&self, _owner: &Principal, _id: &str) -> bool {
        false
    }
}

/// One agent token as its owner sees it in a list: what it is called and may do, never the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTokenInfo {
    /// The id of the stored record (a hash of the token), for `revoke_agent_token`.
    pub id: String,
    pub label: String,
    /// The permission groups the token is narrowed to, sorted.
    pub scopes: Vec<String>,
    /// Unix seconds.
    pub created_at: u64,
    /// Unix seconds; `None` when the token has no end of its own (one made by an account bound to
    /// a Microsoft identity ends after 90 days, N18).
    pub expires_at: Option<u64>,
}

/// The few identity operations the OAuth authorization server (D64) needs. Tokens it issues are
/// the scoped agent tokens of D18 with a short life, an audience and a link to their grant.
pub trait OAuthTokens: Send + Sync {
    /// The person's principal (current groups); `None` when unknown or disabled.
    fn principal_of(&self, user: &str) -> Option<Principal>;
    /// A scoped agent token for `owner` that lives `ttl_secs`, works only for `audience` and
    /// belongs to `grant`. Returns the token (shown once) and its id (for `revoke_token_id`).
    /// Scopes must be groups the owner holds.
    fn issue_oauth_access(
        &self,
        owner: &str,
        scopes: &[String],
        label: &str,
        ttl_secs: u64,
        audience: &str,
        grant: &str,
    ) -> Result<(String, String), String>;
    /// As `issue_oauth_access`, for the access token of a mobile app (the D64 amendment): the
    /// token resolves to the person themselves, with the groups of `scopes` and no more, not to an
    /// agent, and it works only while the `device` record `device` is in force. Scopes must be
    /// groups the owner holds.
    #[allow(clippy::too_many_arguments)]
    fn issue_mobile_access(
        &self,
        _owner: &str,
        _scopes: &[String],
        _label: &str,
        _ttl_secs: u64,
        _audience: &str,
        _grant: &str,
        _device: &str,
    ) -> Result<(String, String), String> {
        Err("this identity provider issues no tokens for mobile apps".into())
    }
    /// The credential epoch of the account `user`: a value that changes whenever a password, a
    /// second factor, a passkey, the groups or the state of the account change in a way that ends
    /// sign-ins (a new password, a reset, a disable, an offboarding, new groups). `Ok(None)` for an
    /// account that never changed or does not exist; a lookup the store refused is an error, never
    /// "unchanged". A sign-in flow and a code are bound to it, so that what was begun before such a
    /// change cannot finish after it.
    fn credential_epoch(&self, _user: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Whether the account `user` signs in with Microsoft only (D91). A policy that restricts
    /// reads this, so a lookup the store refused, an account that does not exist and an identity
    /// provider that cannot say are errors and never "no": a caller that gets an error ends the step
    /// (the consent page is not shown, the decision is not taken, the exchange of the code answers
    /// 503 and gives the code back) and never goes on as for an account that is not Microsoft-only.
    fn is_microsoft_only(&self, _user: &str) -> Result<bool, String> {
        Err(
            "this identity provider cannot say whether an account signs in with Microsoft only"
                .into(),
        )
    }
    /// Revoke a token by the id `issue_oauth_access` returned.
    fn revoke_token_id(&self, id: &str) -> bool;
    /// As `revoke_token_id`, but a call the store refused is an error ("try again"), not `false`
    /// ("there was no such token").
    fn try_revoke_token_id(&self, id: &str) -> Result<bool, String> {
        Ok(self.revoke_token_id(id))
    }
    /// Revoke a session token that was only needed to prove a sign-in.
    fn revoke_session(&self, token: &str) -> bool;
    /// The grant an access token belongs to.
    fn grant_of(&self, token: &str) -> Option<String>;
    /// Append to the security event log (never a token, a code or a secret).
    fn audit(&self, user: &str, kind: &str, actor: &str, detail: &str);
}

/// What the first (or second) sign-in step produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginOutcome {
    Session {
        token: String,
        /// The session is limited to two-factor enrolment because the instance requires it.
        mfa_enrolment_required: bool,
        /// The session is limited to changing the password because an administrator reset it.
        password_change_required: bool,
    },
    MfaRequired {
        mfa_token: String,
    },
}

/// Why a two-factor call failed; the HTTP layer maps each to a status code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MfaError {
    /// Bad input or wrong state (already enrolled, nothing pending): 400.
    Invalid(String),
    /// A wrong code: 401 `invalid_code`.
    Denied(String),
    /// A wrong password: 401 `invalid_password`.
    BadPassword,
    /// The `mfa_token` is unknown, spent or older than five minutes: 401 `mfa_expired`.
    Expired,
    /// Too many attempts: 429.
    Locked(String),
    /// The caller may not do this (not an admin): 404, like an unknown command.
    NotFound,
    /// The server cannot do it (no `OBOP_SECRET_KEY`): 503.
    Unavailable(String),
}

/// Two-factor management of the signed-in human (D53). `session` is the bearer token of the
/// caller's session, so a limited session can be lifted once enrolment is confirmed.
pub trait MfaApi: Send + Sync {
    fn status(&self, p: &Principal) -> Result<serde_json::Value, MfaError>;
    /// Start enrolment: a fresh secret (base32 and `otpauth://`), nothing active yet.
    fn begin(&self, p: &Principal) -> Result<serde_json::Value, MfaError>;
    /// A valid code activates the pending secret and returns the recovery codes, once.
    fn confirm(
        &self,
        p: &Principal,
        session: &str,
        code: &str,
    ) -> Result<serde_json::Value, MfaError>;
    /// Needs the password and a current code or a recovery code. Signs out every session of the
    /// person (a stolen session must not outlive the second factor).
    fn disable(
        &self,
        p: &Principal,
        password: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<(), MfaError>;
    /// As `disable`, keeping the session the call came from signed in.
    fn disable_in_session(
        &self,
        p: &Principal,
        _session: &str,
        password: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<(), MfaError> {
        self.disable(p, password, code, recovery_code)
    }
    fn regenerate_recovery(
        &self,
        p: &Principal,
        password: &str,
        code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<serde_json::Value, MfaError>;
    /// `platform.admin` removes another user's second factor; never one's own.
    fn admin_reset(&self, admin: &Principal, target: &str) -> Result<(), MfaError>;

    // ---- sessions, password and accounts (B7) -------------------------------------------

    /// The person's own sessions: when they started, when they end, which one this is. Nothing
    /// in the answer can be used as a credential.
    fn sessions(&self, _p: &Principal, _session: &str) -> Result<serde_json::Value, MfaError> {
        Err(MfaError::NotFound)
    }
    /// Sign the person out: every session, or every one but the calling session. Returns how
    /// many ended. Agent tokens issued by the person are separate credentials and stay.
    fn revoke_sessions(
        &self,
        _p: &Principal,
        _session: &str,
        _keep_current: bool,
    ) -> Result<usize, MfaError> {
        Err(MfaError::NotFound)
    }
    /// Change one's own password: needs the current password and, when two-factor is on, a
    /// code or recovery code. Ends the person's other sessions.
    fn change_password(
        &self,
        _p: &Principal,
        _session: &str,
        _current: &str,
        _new: &str,
        _code: Option<&str>,
        _recovery_code: Option<&str>,
    ) -> Result<(), MfaError> {
        Err(MfaError::NotFound)
    }
    /// `platform.admin` lists the accounts (never a hash or a secret).
    fn users(&self, _admin: &Principal) -> Result<serde_json::Value, MfaError> {
        Err(MfaError::NotFound)
    }
    /// `platform.admin` disables or enables another account. Disabling ends its sessions and
    /// blocks its tokens; it is refused for oneself and for the last enabled administrator.
    fn set_user_disabled(
        &self,
        _admin: &Principal,
        _target: &str,
        _disabled: bool,
    ) -> Result<(), MfaError> {
        Err(MfaError::NotFound)
    }
    /// `platform.admin` sets a temporary password for another account: its sessions end and the
    /// person must choose a new password at the next sign-in.
    fn reset_user_password(
        &self,
        _admin: &Principal,
        _target: &str,
        _temporary: &str,
    ) -> Result<(), MfaError> {
        Err(MfaError::NotFound)
    }
}

/// Where a WebAuthn ceremony takes place, as the server sees it (D65). The HTTP layer derives it
/// from the public URL (or, without one, the request) so the origin and the relying party id can
/// never come from the browser's own claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebauthnCtx {
    /// The relying party id: the host of the origin, no port.
    pub rp_id: String,
    /// The origin the browser must report in `clientDataJSON` (scheme, host, port).
    pub origin: String,
    /// Shown by the authenticator next to the account.
    pub rp_name: String,
    /// The client address, for rate limits.
    pub ip: String,
}

/// What a person proves again before a passkey is added, renamed or removed: the password, and
/// when a second factor is on, a code, a recovery code or a passkey proof given beforehand
/// (`PasskeyApi::proof`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Reauth<'a> {
    pub password: &'a str,
    pub code: Option<&'a str>,
    pub recovery_code: Option<&'a str>,
}

/// Passkey management and sign-in (WebAuthn, D65). Credentials are JSON as the browser's
/// `PublicKeyCredential` gives them, with every binary field base64url encoded.
pub trait PasskeyApi: Send + Sync {
    /// The person's passkeys (names, dates, flags; never anything usable as a credential).
    fn list(&self, p: &Principal, ctx: &WebauthnCtx) -> Result<serde_json::Value, MfaError>;
    /// Start adding a passkey: needs the password again (and a second factor when one is on).
    /// Returns `publicKey` creation options and consumes nothing but the re-authentication.
    fn register_options(
        &self,
        p: &Principal,
        ctx: &WebauthnCtx,
        reauth: &Reauth<'_>,
    ) -> Result<serde_json::Value, MfaError>;
    /// Finish adding it. The first second factor of a person also returns recovery codes, once.
    fn register_finish(
        &self,
        p: &Principal,
        session: &str,
        ctx: &WebauthnCtx,
        name: &str,
        credential: &serde_json::Value,
    ) -> Result<serde_json::Value, MfaError>;
    fn rename(
        &self,
        p: &Principal,
        id: &str,
        name: &str,
        reauth: &Reauth<'_>,
    ) -> Result<(), MfaError>;
    /// Remove one; refused when it is the last second factor and the policy requires one.
    /// Every other session of the person ends.
    fn remove(
        &self,
        p: &Principal,
        session: &str,
        id: &str,
        reauth: &Reauth<'_>,
    ) -> Result<(), MfaError>;
    /// Allow or forbid signing in with a passkey alone (user verification required).
    fn set_passwordless(
        &self,
        p: &Principal,
        on: bool,
        reauth: &Reauth<'_>,
    ) -> Result<(), MfaError>;
    /// `publicKey` request options for proving possession of a passkey inside a session.
    fn proof_options(
        &self,
        p: &Principal,
        ctx: &WebauthnCtx,
    ) -> Result<serde_json::Value, MfaError>;
    /// Verify that assertion; for the next 60 seconds one re-authentication of that person
    /// accepts it in place of a code.
    fn proof(
        &self,
        p: &Principal,
        ctx: &WebauthnCtx,
        credential: &serde_json::Value,
    ) -> Result<(), MfaError>;
    /// Request options for signing in: for the second step when `mfa_token` is given, else
    /// usernameless (discoverable credentials).
    fn passkey_login_options(
        &self,
        ctx: &WebauthnCtx,
        mfa_token: Option<&str>,
    ) -> Result<serde_json::Value, MfaError>;
    /// Request options for signing in with a passkey alone after the person typed a name
    /// (username-first, E7c): the passkeys of that name that may sign in, or stand-in ids that are
    /// the same on every ask when there are none, so the answer does not say whether the name
    /// exists. For keys that do not keep the name themselves (some hardware keys).
    fn passkey_login_options_for(
        &self,
        _ctx: &WebauthnCtx,
        _username: &str,
    ) -> Result<serde_json::Value, MfaError> {
        Err(MfaError::Invalid("not offered here".into()))
    }
    /// Verify the assertion: the second step with `mfa_token`, else passwordless sign-in.
    fn passkey_login(
        &self,
        ctx: &WebauthnCtx,
        mfa_token: Option<&str>,
        credential: &serde_json::Value,
    ) -> Result<LoginOutcome, MfaError>;
    /// [`PasskeyApi::passkey_login`], with, for a sign-in by passkey alone, who it was for and the
    /// credential epoch the check of the assertion compared: the baseline an OAuth flow keeps, so
    /// that a change of credentials that commits after the check is seen by the later compares
    /// (docs/ISSUES.md L19). `None` for the second step, whose epoch the first step read.
    #[allow(clippy::type_complexity)]
    fn passkey_login_seen(
        &self,
        ctx: &WebauthnCtx,
        mfa_token: Option<&str>,
        credential: &serde_json::Value,
    ) -> Result<(LoginOutcome, Option<(String, Option<String>)>), MfaError> {
        self.passkey_login(ctx, mfa_token, credential)
            .map(|out| (out, None))
    }
    /// The second-step methods a pending sign-in offers: `totp` and `passkey`.
    fn methods(&self, mfa_token: &str) -> Vec<&'static str>;
}

pub mod accounts;
pub mod aggregate;
pub mod blobs;
pub mod brand;
pub mod collate;
pub mod csv;
pub mod devices;
pub mod document;
mod engine;
pub mod errors;
mod guards;
pub mod import_map;
pub mod indexes;
pub mod inline_pdf;
pub mod json;
mod kinds;
mod observe;
mod paging;
pub mod pay;
pub(crate) mod pgnum;
pub mod plans;
pub mod public;
pub mod pushdown;
pub mod query;
pub mod route_owner;
pub mod service;
pub mod setup;
pub mod shapes;
pub mod sign;
pub mod sso;
pub mod store;

pub use accounts::{AccountsApi, NewUser};
pub use blobs::{BlobError, BlobService, Served, clean_filename, disposition};
pub use brand::{DEFAULT_TITLE as DEFAULT_SITE_TITLE, FAVICON_KEY as SITE_FAVICON_KEY, SiteRead};
pub use engine::bulk::has_stored_answer;

/// Make the unique indexes (D57) that the models of `defs` declare, for a module that registers
/// its own handlers (the generic command path does it for the others). A database that refuses one
/// is told once on the log and still answers right, by scanning. The built-in module `ai` uses it
/// for the two indexes that find a chat's messages and a person's chats.
pub fn ensure_unique_indexes<'a>(
    backend: &dyn obop_storage::Backend,
    module: &str,
    defs: impl IntoIterator<Item = &'a obop_registry::ModelDef>,
) {
    engine::seq::ensure_indexes(backend, module, defs);
}
pub use engine::crud::STAMP as ACTION_STAMP;
pub use engine::{Actor, ClockFn};
pub use inline_pdf::{INLINE_PDF_NAME, MAX_INLINE_PDF, inline_pdf};
pub use pay::{FakeView, HookReply, PaymentHooks, PaymentPort, PaymentView, StartPayment, Started};
pub use public::{
    Adjust, Lookup, PublicApi, PublicFilter, PublicRead, PublicReceipt, PublicRecord, PublicSpec,
    PublicSubmit, Receipt, Submission, SubmitError,
};
pub use service::{NewKey, ServiceApi, ServiceError, ServiceUse};
pub use setup::{SetupApi, SetupError, SetupRequest, SetupStatus};
pub use sign::{Client as SignClient, DoorError, SignForm, SignService};
pub use sso::{
    AnonGroup, AnonLine, SsoApi, SsoEndpoints, SsoError, SsoFlowSignIn, SsoGrantRow, SsoIdentity,
    SsoLeg, SsoOpenChange, SsoProfile, SsoProvider,
};
pub use store::Store;

pub mod names {
    /// `POST /api/party/get` -> `party.get`
    pub fn from_rest(method: &str, path: &str) -> Option<String> {
        let rest = path.strip_prefix("/api/")?;
        let (model, cmd) = rest.split_once('/')?;
        (method == "POST" && !cmd.contains('/')).then(|| format!("{model}.{cmd}"))
    }
    /// MCP tool `party__get` -> `party.get` (double underscore: ids may contain single ones)
    pub fn from_mcp(tool: &str) -> Option<String> {
        tool.split_once("__").map(|(m, c)| format!("{m}.{c}"))
    }
    /// CLI `party get` -> `party.get`
    pub fn from_cli(words: &[&str]) -> Option<String> {
        match words {
            [m, c] => Some(format!("{m}.{c}")),
            _ => None,
        }
    }
    pub fn to_mcp(id: &str) -> String {
        id.replacen('.', "__", 1)
    }
}

#[cfg(test)]
mod action_rules_tests;
#[cfg(test)]
mod assert_lang_tests;
#[cfg(test)]
mod bulk_write_tests;
#[cfg(test)]
mod collation_tests;
#[cfg(test)]
mod document_tests;
#[cfg(test)]
mod engine_tests;
#[cfg(test)]
mod guard_tests;
#[cfg(test)]
mod hints_tests;
#[cfg(test)]
mod implied_tests;
#[cfg(test)]
mod import_map_tests;
#[cfg(test)]
mod indexes_tests;
#[cfg(test)]
mod keyexpr_parity;
#[cfg(test)]
mod kinds_tests;
#[cfg(test)]
mod limits_tests;
#[cfg(test)]
mod lock_timeout_tests;
#[cfg(test)]
mod lookup_tests;
#[cfg(test)]
mod mask_restore_tests;
#[cfg(test)]
mod masked_guess_tests;
#[cfg(test)]
mod observe_tests;
#[cfg(test)]
mod one_way_tests;
#[cfg(test)]
mod paging_tests;
#[cfg(test)]
mod pattern_fixture_tests;
#[cfg(test)]
mod plans_tests;
#[cfg(test)]
mod pushdown_tests;
#[cfg(test)]
mod read_only_tests;
#[cfg(test)]
mod required_json_null_tests;
#[cfg(test)]
mod shows_option_tests;
#[cfg(test)]
mod sso_anon_tests;
#[cfg(test)]
mod sysfields_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod unique_bench;
#[cfg(test)]
mod unique_start_tests;
#[cfg(test)]
mod unique_tests;
#[cfg(test)]
mod wide_dates_tests;
