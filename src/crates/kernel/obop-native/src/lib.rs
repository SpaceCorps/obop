//! The native module API (D98, C2): what a customer's crate implements to put its own module into
//! its own build of obop, and the context it is handed. A customer build is a Rust workspace that
//! depends on obop's crates at one exact commit, lists its modules in an `obop::Build` and calls
//! `obop::run`. The stock binary lists none.
//!
//! The native API is this crate (the trait, [`Ctx`] and [`NATIVE_API_VERSION`]) together with the
//! types that a module's code has to name to implement the trait, and [`NATIVE_API_VERSION`]
//! counts its breaking changes. Those types are, from `obop_registry`, `Module`, `ModuleMeta`
//! (made by `ModuleMeta::customer` and its builder methods, never by a struct literal), `ModelDef`,
//! `FieldDef` and `CommandDef`, and from `obop_commands`, `Value`, `Dispatcher` (`register_crud`
//! and `register`) and `Store`; and, re-exported here, the migration types below. A build also
//! names the types it hands to `obop::Build::route_tree` and `obop::Build::provider` (D102, D101):
//! from `obop_http`, `RouteTree`, `Route`, `KeyReader`, `Upstream` and `Owner` with the types their
//! builder methods take, from `obop_connectors`, `Provider` (made by `Provider::native`, then set
//! through its public fields, such as `direction`, `max_classes` and `sessions`) and
//! `SessionPurpose`, and from `obop_types`, `DataClass`; these are in the native API too (Q211).
//! Everything else in obop's crates is internal and may change without a bump, even where Rust
//! lets a customer crate name it.
//!
//! The builder methods of `obop::Build` are in the native API too: `stock`, `module`, `optional`,
//! `with_optional_modules` (D98 C3; the owner's ruling of 2026-12-02, OR-49), `identity`,
//! `module_sql`, `route_tree`, `provider` and `is_stock`. `tests/surface.rs` lists them by their
//! signatures, so a new public method of `Build` is an edit of that list, and removing one or
//! changing a signature or a meaning bumps the number.
//!
//! Only this crate's own exports (the trait, `Ctx` and the version, and the eight of a module's own
//! SQL, D99: its handle, `Row`, `ToSql`, for its session `SqlSession` and `DatabaseLocale`, and for
//! its migrations `ModuleMigration`, `StepClass` and `SqlKind`; for erasing a person
//! `PersonTable` and `EraseTx`; and, since D100 Decision 12, the module's jobs: `JobHandler` and
//! the job types re-exported from `obop_jobs`; since D100 Decision 13, a handler that acts as an
//! account: `JobAccount` and `AccountUse`, whose calls answer `Response` and `CallError` of
//! `obop_commands`, which are in the native API with them) and the public
//! methods of `obop::Build` are pinned by a test (`tests/surface.rs`); `ModuleMigration` has private fields and
//! the two enums are `#[non_exhaustive]`, so that they can grow without a bump. The types of the
//! other crates named above are pinned by compilation: the fixture `examples/native-build` is a
//! customer crate that CI builds against them, so a change that breaks it is a change to the
//! native API and bumps the number. `docs/CUSTOMER-BUILDS.md` is the guide for the author of such
//! a crate.
//!
//! A native module is trusted code. It runs in the same process as the rest of obop, with the
//! same access to every record and every sealed secret of its own instance, and it is not
//! sandboxed (D98, Threat model).

use obop_commands::{CallError, Dispatcher, Principal, Response, Store, Value};
use obop_connectors::Runtime as Connectors;
use obop_registry::Module;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// A module's own SQL (D99): the handle that runs its static statements on the module pool as its
/// own database role, and the two types a statement's parameters and rows are made of. A module
/// that declares SQL ([`NativeModule::declares_sql`]) finds its handle in [`Ctx::sql`].
pub use obop_storage::TableClass;
pub use obop_storage::modsql::{ModuleSql, Row, ToSql};

/// What a module's SQL runs under (D99 Decision 5): what `NativeModule::sql_session` returns. The
/// time zone and the date style of every statement, and the locale the database must have.
pub use obop_storage::modsql::{DatabaseLocale, SqlSession};

/// A module's SQL migration steps (D99, S2): what `NativeModule::migrations` returns. A step is
/// `ModuleMigration::sql(name, text)` (all statements and the ledger row in one transaction) or
/// `ModuleMigration::concurrent(name, text)` (one statement per transaction, resumable), with its
/// class (`StepClass`: expand, backfill or contract), the tables it works on at scale and whether
/// it needs downtime.
pub use obop_migrate::{Class as StepClass, ModuleMigration, SqlKind};

/// Reads between modules (D99 Decision 17): what `NativeModule::sql_exports` and
/// `NativeModule::sql_imports` return. An export is a name and a major version, provided by the
/// view `_v<version>_<name>` of the module's own schema; an import names the exporting module, the
/// name and the version, and is read as `mod_<module>._v<version>_<name>` with `SELECT` only.
pub use obop_storage::modlink::{SqlExport, SqlImport};

/// Erasing a person from a module's own tables (D99 Decision 16): what `NativeModule::person_tables`
/// returns (`PersonTable::delete_rows(table, columns)`, which obop erases itself, and
/// `PersonTable::hook_rows(table, columns, rule)`, which the module's own `erase_sql` erases) and the
/// transaction `erase_sql` is handed.
pub use obop_storage::moderase::{EraseTx, PersonTable};

/// The typed layout of a model (D104), declared from Rust: `ModelDef::with_typed(TypedSpec::new(model,
/// IdType::Text, IdDefault::None, fields, enums)?)` gives the model a table of its own on
/// PostgreSQL, with the columns of `TypedField::new(name, PgType::...)` and the contract of
/// D104 Decision 2 on every backend. A module that reads the table in its own SQL
/// (`NativeModule::sql_reads`) needs this declaration, since a model on the document layout has
/// no columns to read. These types are part of the native API from D99 Decision 18 on: a change
/// to them that breaks a module bumps `NATIVE_API_VERSION`.
pub use obop_storage::typed::{
    DefaultForm, EnumDef, Gen, IdDefault, IdType, Identity, PgType, TypedField, TypedSpec,
};

/// Reads of the module's own typed models (D99 Decision 18): what `NativeModule::sql_reads`
/// returns. A read names a model of the module that is on the typed layout (D104) and the columns
/// of its table that the module's SQL may `SELECT`; personal or sensitive columns are named apart,
/// with `with_personal`.
pub use obop_storage::modread::SqlRead;

/// A module's jobs (D100 Decision 12, J04 and J07): what `NativeModule::job_handlers` and
/// `NativeModule::schedules` are made of, the module's handle in [`Ctx::jobs`] and what its calls
/// answer. `NewJob` and `NewSchedule` are made with their `new` and builder methods, never by a
/// struct literal, so that a field can be added without a bump; the enums are
/// `#[non_exhaustive]`.
pub use obop_jobs::{
    Backoff, Claim, Enqueued, Fire, FireOutcome, HandlerCtx, Job, JobError, Missed, ModuleJobs,
    NewJob, NewSchedule, Outcome, QueueStats, RetryClass, Run, Schedule, State,
};

/// The version of this API: an integer that counts its breaking changes (D98 Decision 6). A
/// module states the number it was written for ([`NativeModule::native_api`]) and the build
/// refuses to start with a module that states another one, so that moving the pin of obop to a
/// commit with a changed API stops at the line that says so and not in the middle of a request.
pub use obop_types::NATIVE_API_VERSION;

/// A module written in Rust and compiled into a customer's build of obop.
///
/// It declares itself in the same terms as a built-in module: a [`Module`] with its models and
/// their commands, and its metadata (`ModuleMeta::customer`, which carries the customer's author
/// and licence and the origin "customer"). Binding the handlers of those commands is `register`,
/// as it is for a built-in module. The surfaces (the command line, REST, MCP, OpenAPI, the
/// metadata of the back office) are generated from the registry as for every module, so a module
/// has all of them or none.
pub trait NativeModule: Send + Sync + 'static {
    /// The [`NATIVE_API_VERSION`] this module was written against. Write
    /// `obop_native::NATIVE_API_VERSION` when the module has been checked against the API of the
    /// pinned commit, and a number only to hold a module back on purpose.
    fn native_api(&self) -> u32;

    /// The module's id, models, commands and metadata. It is called more than once and must
    /// return the same module each time. The id is the module's namespace: lowercase letters,
    /// digits and underscores, starting with a letter, at most 40 characters, and not the id of
    /// any module that is already registered. A model of the module must not have the name of a
    /// model that is already registered.
    fn module(&self) -> Module;

    /// Bind the handlers and guards of the module: normally `ctx.dispatcher.register_crud` for the
    /// models that have the generated commands, then the handlers of the custom commands. It
    /// runs once per app, after the built-in modules and before the installer of packages, so
    /// that the clash and dependency checks of packages cover this module. Every model that
    /// `module()` declares must be registered here; a build refuses a module that leaves one out.
    fn register(&self, ctx: &Ctx);

    /// Whether the module owns SQL tables of its own, in the schema `mod_<id>` of the instance's
    /// PostgreSQL database (D99). Default false. A module that says true gets a [`ModuleSql`] in
    /// [`Ctx::sql`] and its statements run on a pool of their own, as a database role that can use
    /// that schema and nothing of obop's. An app is refused, with the module's name, when the
    /// instance is not on PostgreSQL, when `OBOP_MODULE_DATABASE_URL` is not set or when the roles
    /// are not as D99 says; `obop modules sql provision` makes them. The tables themselves are made
    /// by the module's migration steps ([`NativeModule::migrations`]).
    fn declares_sql(&self) -> bool {
        false
    }

    /// What the module's SQL runs under (D99 Decision 5): the time zone and the date style that
    /// every call of [`Ctx::sql`] and every migration step set for themselves, and, when declared,
    /// the locale the database must have been created with. An app is refused, with the module's
    /// name, on a database of another locale or on a server that does not know the time zone.
    /// Default: `UTC`, `ISO, MDY`, any locale. A module that declares something else must also
    /// return true from [`declares_sql`]. It must return the same value each time.
    ///
    /// [`declares_sql`]: NativeModule::declares_sql
    fn sql_session(&self) -> SqlSession {
        SqlSession::new()
    }

    /// The module's SQL migration steps, in order (D99, S2): what makes and changes the tables of
    /// its schema `mod_<id>`. The step's number is its place in the list, counted from 1, and the
    /// list only grows at its end: a step that has run on a database is never edited (its text is
    /// checksummed in the migration ledger and a change stops the server from starting) and never
    /// removed. A module that returns steps must also return true from [`declares_sql`].
    ///
    /// Each step is SQL text, normally `include_str!("../sql/0001_<what>.sql")`, in which
    /// `{schema}` is the schema's name, and it is read by a lint before it is stored or run
    /// (`obop modules check` shows what it refuses): no dynamic SQL, no `SECURITY DEFINER`,
    /// nothing outside `{schema}`, no grants and no role changes. The steps run with `obop
    /// migrate run`, under the same gates as obop's own (a verified backup first, the stored plan,
    /// the rehearsal), as the owner role, in one transaction with their ledger row; the platform
    /// grants the module's role what it needs. Default: none. The list must be the same each time
    /// it is called.
    ///
    /// [`declares_sql`]: NativeModule::declares_sql
    fn migrations(&self) -> Vec<ModuleMigration> {
        Vec::new()
    }

    /// What the module says about the tables of its schema, for backup and restore (D99, S3a):
    /// `(table, class)` with the bare table name. A table that is not listed is
    /// [`TableClass::Authoritative`]: its rows are the only copy and are in every backup. A table
    /// the module lists as [`TableClass::Derived`] (a job of the module rebuilds it) or
    /// [`TableClass::Cache`] (it may start empty) is left out of a backup and is empty after a
    /// restore. Declaring a table `Derived` or `Cache` is the module author's promise that nothing
    /// is lost without it. Default: none, so every table is `Authoritative`.
    fn sql_table_classes(&self) -> Vec<(&'static str, TableClass)> {
        Vec::new()
    }

    /// The views of its own schema that this module offers to other modules (D99 Decision 17): a
    /// name and a major version each (`SqlExport::new("person", 1)` is the view `_v1_person`, which
    /// one of the module's own migration steps makes). The view reads this module's schema only, is
    /// owned by the role that runs the steps and is a plain view; a module that imports it is
    /// granted `SELECT` on exactly that view and nothing else of this module's. A breaking change
    /// to the columns is a new major version, and the old one stays while any module imports it.
    /// A module that returns exports must also return true from [`declares_sql`]. Default: none.
    /// It must return the same value each time.
    ///
    /// [`declares_sql`]: NativeModule::declares_sql
    fn sql_exports(&self) -> Vec<SqlExport> {
        Vec::new()
    }

    /// The views of other modules that this module reads (D99 Decision 17):
    /// `SqlImport::new("<module id>", "<name>", <version>)`. The exporting module must be in the
    /// build, on, and declare that export, or the build is refused. The module's own migration steps
    /// and calls may name the view as `mod_<module id>._v<version>_<name>` and only read it; its
    /// group role is granted `SELECT` on that view and nothing else of the other module's schema.
    /// Without the declaration there is no way across. A module that returns imports must also
    /// return true from [`declares_sql`]. Default: none. It must return the same value each time.
    ///
    /// [`declares_sql`]: NativeModule::declares_sql
    fn sql_imports(&self) -> Vec<SqlImport> {
        Vec::new()
    }

    /// Whether the module keeps rows about a person in its own SQL tables (D99 Decision 16).
    /// Default false. A module that says true must also return true from [`declares_sql`] and
    /// declare the tables in [`person_tables`], and `obop modules sql erase` then erases a person
    /// from them.
    ///
    /// [`declares_sql`]: NativeModule::declares_sql
    /// [`person_tables`]: NativeModule::person_tables
    fn holds_personal_data(&self) -> bool {
        false
    }

    /// The tables of the module's schema that are keyed by a person, each with the column or
    /// columns that carry the key and how it is erased (D99 Decision 16): `PersonTable::delete_rows`
    /// for a table obop deletes the person's rows from, `PersonTable::hook_rows` for a table the
    /// module's own [`erase_sql`] erases (a history that is anonymised in place). They are erased
    /// in this order, so a table that points at another is listed first. Needs no database. A
    /// module that returns tables must also return true from [`holds_personal_data`], and the
    /// reverse. Default: none. It must return the same value each time.
    ///
    /// [`erase_sql`]: NativeModule::erase_sql
    /// [`holds_personal_data`]: NativeModule::holds_personal_data
    fn person_tables(&self) -> Vec<PersonTable> {
        Vec::new()
    }

    /// Erase the person `tx.subject()` from `table`, a table that [`person_tables`] declared with
    /// `PersonTable::hook_rows`, and say how many rows were erased. In a dry run (`tx.dry_run()`) count
    /// the rows instead and change nothing; the transaction is read only then, so a write is
    /// refused. Run as the module's role, in the one transaction of the whole erase: a failure
    /// here rolls back the erase of every module. Every statement is a `&'static str` with bound
    /// parameters. The return value is a count and never a value of a row. The default refuses,
    /// so a module that declares a hook table and forgets to write the hook fails its first dry
    /// run, before anything changes.
    ///
    /// [`person_tables`]: NativeModule::person_tables
    fn erase_sql(&self, tx: &mut EraseTx<'_>, table: &str) -> Result<u64, String> {
        let _ = tx;
        Err(format!(
            "the table {table} is declared with a hook rule, and the module does not implement erase_sql"
        ))
    }

    /// The typed tables of this module's own models that its SQL reads (D99 Decision 18):
    /// `SqlRead::new("<model>", &["<column>", ...])`, with `.with_personal(&[...])` for the columns
    /// of personal or sensitive data. The model must belong to this module and be on the typed
    /// layout (`ModelDef::with_typed`); a column is `id` or a stored field, and a field that is
    /// secret, unclassified (counted as secret), hidden or computed is refused; a column that is
    /// personal or sensitive is refused unless it is named in `with_personal`. The app is refused,
    /// with the module's and the model's name, when any of this is wrong.
    ///
    /// obop grants the module's group role `SELECT` on exactly those columns of the table, and
    /// nothing more on it, and makes the view `_own_<model>` in the module's schema with those
    /// columns, which a migration step and a statement name as `{schema}._own_<model>` and can only
    /// read. SQL applies no row rule, field group or masking (D40, D58, D79): the module sees every
    /// row of those columns. A module that returns reads must also return true from
    /// [`declares_sql`]. Default: none. It must return the same value each time.
    ///
    /// [`declares_sql`]: NativeModule::declares_sql
    fn sql_reads(&self) -> Vec<SqlRead> {
        Vec::new()
    }

    /// The module's job handlers (D100 Decision 12): for each (queue, kind) the function that runs
    /// such a job on a process with the `workers` role. The queue is in the module's namespace:
    /// the module's id, or the id and a dot and more (`visits`, `visits.reminders`); a build
    /// refuses another queue, a pair named twice and more than 64 handlers. Called once per app,
    /// after `register`; a module that is switched off is not asked and has no handler. Default:
    /// none. It must return the same list each time.
    ///
    /// A handler runs on a worker thread of its own under a lease (D100 Decisions 4 to 6) and is
    /// given the module's own [`Ctx`] (its SQL, its jobs, the connectors with the provider
    /// sessions of D101) and its job ([`HandlerCtx`]). Delivery is at least once: a handler whose
    /// effect cannot be repeated makes it idempotent itself. A handler must not hold a database
    /// connection while it waits on a provider: [`ModuleSql`] and the store take a connection per
    /// call and give it back, so do the provider call between calls, never inside a callback that
    /// keeps one. A panic is a failed attempt of the handler's [`JobHandler::on_panic`] class
    /// (retriable unless it says otherwise) and the worker goes on.
    fn job_handlers(&self) -> Vec<JobHandler> {
        Vec::new()
    }

    /// The module's schedules (D100 Decision 12): `NewSchedule::new(id, queue, kind, timetable)`
    /// with its zone, payload and missed-run policy. The id starts with the module's id and a dot
    /// (`visits.daily`) and the queue is in the module's namespace; a build refuses another, a
    /// timetable or zone that is wrong or never fires, an id named twice and more than 64
    /// schedules. A process with the `scheduler` role declares them when it starts (the same call
    /// on every process, every start: the pause and the cursor stay unless the timetable or the
    /// zone changed). A declared schedule that the build no longer declares (its module is
    /// switched off or dropped it) is paused at that start and resumed when a build declares it
    /// again. Default: none. It must return the same list each time.
    fn schedules(&self) -> Vec<NewSchedule> {
        Vec::new()
    }

    /// Fake demo records, written with the demo data of the built-in modules and under the same
    /// rule: only into an instance that holds no parties yet. Does nothing by default.
    fn seed_demo(&self, _ctx: &Ctx) {}
}

/// The function of a job handler: the module's context and the job.
type RunFn = dyn Fn(&Ctx, &HandlerCtx<'_>) -> Outcome + Send + Sync;

/// The function of a handler that acts as an account (D100 Decision 13): the module's context, the
/// job and the account's handle.
type ActingFn = dyn Fn(&Ctx, &HandlerCtx<'_>, &JobAccount) -> Outcome + Send + Sync;

/// What a handler runs: a function of the module's context alone, or one that acts as an account.
#[derive(Clone)]
enum Body {
    Plain(std::sync::Arc<RunFn>),
    Acting {
        account: String,
        run: std::sync::Arc<ActingFn>,
    },
}

/// One job handler of a module (D100 Decision 12): the queue and the kind it runs, the function,
/// the retry class of a panic and, for a handler made with [`JobHandler::acting_as`], the account
/// it acts as (Decision 13).
#[derive(Clone)]
pub struct JobHandler {
    queue: String,
    kind: String,
    on_panic: RetryClass,
    body: Body,
}

impl JobHandler {
    /// Run the jobs of `kind` in `queue` (a queue of the module's namespace) with `run`, which
    /// answers how the attempt ended: `Outcome::Done`, `Outcome::More` with the next cursor,
    /// `Outcome::Blocked` until a time, or a failure (`Outcome::retriable`,
    /// `Outcome::permanent`, with `retry_after` for a provider's `Retry-After`).
    pub fn new<F>(queue: &str, kind: &str, run: F) -> JobHandler
    where
        F: Fn(&Ctx, &HandlerCtx<'_>) -> Outcome + Send + Sync + 'static,
    {
        JobHandler {
            queue: queue.to_string(),
            kind: kind.to_string(),
            on_panic: RetryClass::Retriable,
            body: Body::Plain(std::sync::Arc::new(run)),
        }
    }

    /// Run the jobs of `kind` in `queue` as the local account `account` (D100 Decision 13): `run`
    /// gets, besides the module's context and the job, a [`JobAccount`] whose calls go through the
    /// dispatcher as that account, checked as the account's own calls are (its groups, the rule of
    /// a read-only model, the row rules, approvals as for an account) and logged with the account
    /// and the job. Every job of the pair runs as the account, whether a schedule of the module
    /// made it or the module's own [`ModuleJobs::enqueue`]; a job that a schedule the module does
    /// not declare made (one a person created) is refused.
    ///
    /// The account is an existing account of the instance, named as it signs in (lowercase
    /// letters, digits and `. _ - @`, at most 64 characters), and a build refuses an account that
    /// another module of the build names. obop makes no account for it and gives it nothing: an
    /// administrator creates the account and gives it its groups. At each attempt, and again at
    /// each call, the account must exist, be enabled and hold no administrative group
    /// (`platform.*`, `*.admin`, `*_admin`); else the attempt fails as permanent with the reason
    /// and the security log says so.
    pub fn acting_as<F>(queue: &str, kind: &str, account: &str, run: F) -> JobHandler
    where
        F: Fn(&Ctx, &HandlerCtx<'_>, &JobAccount) -> Outcome + Send + Sync + 'static,
    {
        JobHandler {
            queue: queue.to_string(),
            kind: kind.to_string(),
            on_panic: RetryClass::Retriable,
            body: Body::Acting {
                account: account.to_string(),
                run: std::sync::Arc::new(run),
            },
        }
    }

    /// The retry class of an attempt whose handler panicked: `Retriable` (the default) counts a
    /// failure and retries with backoff up to the job's maximum; `Permanent` dead-letters the job
    /// at once, for a handler whose panic means the job itself is wrong.
    pub fn on_panic(mut self, class: RetryClass) -> JobHandler {
        self.on_panic = class;
        self
    }

    pub fn queue(&self) -> &str {
        &self.queue
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn panic_class(&self) -> RetryClass {
        self.on_panic
    }

    /// The account the handler acts as: `Some` for a handler made with [`JobHandler::acting_as`].
    pub fn account(&self) -> Option<&str> {
        match &self.body {
            Body::Plain(_) => None,
            Body::Acting { account, .. } => Some(account),
        }
    }

    /// Run the handler for one job. A panic is caught and answered as a failure of the handler's
    /// panic class, with the panic's message as the reason. For obop's own runner and the test kit.
    ///
    /// A handler that acts as an account is run by [`JobHandler::run_as`], with the account's
    /// handle; given none, its attempt fails as permanent and the function is not called.
    pub fn run(&self, ctx: &Ctx, job: &HandlerCtx<'_>) -> Outcome {
        match &self.body {
            Body::Plain(run) => caught(self.on_panic, || run(ctx, job)),
            Body::Acting { account, .. } => Outcome::permanent(&format!(
                "the handler {}/{} acts as the account {account} and was run without its handle",
                self.queue, self.kind
            )),
        }
    }

    /// Run the handler for one job with the handle of the account it acts as. A handler that acts
    /// as no account ignores the handle. For obop's own runner and the test kit, which open the
    /// handle ([`JobAccount::open`]) for the account that [`JobHandler::account`] names.
    pub fn run_as(&self, ctx: &Ctx, job: &HandlerCtx<'_>, account: &JobAccount) -> Outcome {
        match &self.body {
            Body::Plain(run) => caught(self.on_panic, || run(ctx, job)),
            Body::Acting { run, .. } => caught(self.on_panic, || run(ctx, job, account)),
        }
    }
}

/// Run a handler's function, answering a panic as a failure of the class `on_panic` with the
/// panic's message as the reason. A free function, so that the pin of the trait's methods in
/// `tests/surface.rs` (every line that starts with four spaces and `fn`) sees only the trait.
fn caught(on_panic: RetryClass, f: impl FnOnce() -> Outcome) -> Outcome {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(outcome) => outcome,
        Err(p) => {
            let reason = obop_jobs::panic_reason(&*p);
            match on_panic {
                RetryClass::Permanent => Outcome::permanent(&reason),
                _ => Outcome::retriable(&reason),
            }
        }
    }
}

/// What resolves the name of an account to its principal at the moment of a call: `Ok(None)` for
/// an account that does not exist or is disabled, `Err` for a store that did not answer. obop's
/// runner hands [`JobAccount::open`] the one of the instance's accounts.
type Resolve = dyn Fn(&str) -> Result<Option<Principal>, String> + Send + Sync;

/// The groups no account a job acts as may hold (D100 Decision 13): the platform's own groups and
/// every administrative group, `platform.*`, `*.admin` and `*_admin`. `None` when the account
/// holds none of them.
fn administrative(groups: &std::collections::HashSet<String>) -> Option<String> {
    let mut held: Vec<&str> = groups
        .iter()
        .map(String::as_str)
        .filter(|g| g.starts_with("platform.") || g.ends_with(".admin") || g.ends_with("_admin"))
        .collect();
    held.sort_unstable();
    held.first().map(|g| (*g).to_string())
}

/// The account `name` as a principal now, narrowed to its own groups, or why it cannot act.
/// A free function, for the same reason as [`caught`].
fn principal_of(name: &str, resolve: &Resolve) -> Result<Principal, (RetryClass, String)> {
    let found = resolve(name).map_err(|e| {
        (
            RetryClass::Retriable,
            format!("the account {name} could not be read: {e}"),
        )
    })?;
    let Some(p) = found else {
        return Err((
            RetryClass::Permanent,
            format!("the account {name} does not exist or is disabled"),
        ));
    };
    if p.kind != obop_commands::PrincipalKind::User || p.id != *name {
        return Err((
            RetryClass::Permanent,
            format!("{name} is not a local account of this instance"),
        ));
    }
    if let Some(g) = administrative(&p.groups) {
        return Err((
            RetryClass::Permanent,
            format!(
                "the account {name} holds the administrative group {g}, and a job may not act as an account that holds platform.*, *.admin or *_admin"
            ),
        ));
    }
    // Narrowed to its own groups: the same permissions, and not a person (D97: a person
    // decides plans; `Principal::is_person` is false for a principal with scopes).
    let groups = p.groups.clone();
    Ok(Principal {
        scopes: Some(groups),
        ..p
    })
}

/// The handle of the account a job handler acts as (D100 Decision 13), for one attempt of one job.
///
/// Every [`JobAccount::call`] reads the account again, so an account that an administrator
/// disables, offboards or gives an administrative group during an attempt is refused from its next
/// call, as its sessions are; such an attempt then ends as a permanent failure whatever the
/// handler answers. A call is the account's own call narrowed to its own groups: the same groups,
/// the rule of a read-only model (D103: the account must hold the write group by name), the row
/// rules and field groups, and approvals as for an account (an approval is asked of an agent, so
/// a command that needs one runs as it does for the account), on the REST surface. It is not a
/// person: the commands only a person may run (deciding a plan, D97) do not exist for it, and it
/// cannot change the account itself. The writes of a call carry the account as their author, the
/// surface `job` and the request `job:<job id>`.
pub struct JobAccount {
    name: String,
    job: String,
    dispatcher: Arc<Dispatcher>,
    resolve: Arc<Resolve>,
    used: std::sync::Mutex<AccountUse>,
}

/// What an attempt did with its account: the calls, the calls that were refused, and why the
/// account could no longer be used when it went away during the attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccountUse {
    pub calls: u32,
    pub refused: u32,
    pub lost: Option<String>,
}

impl JobAccount {
    /// Open the handle of `account` for the job `job_id`: the account must exist, be enabled and
    /// hold no administrative group. The error is the class and the reason of the failed attempt:
    /// `Permanent` for an account that is missing, disabled or administrative, `Retriable` for a
    /// store that did not answer. For obop's own runner and the test kit.
    pub fn open(
        account: &str,
        job_id: &str,
        dispatcher: Arc<Dispatcher>,
        resolve: Arc<Resolve>,
    ) -> Result<JobAccount, (RetryClass, String)> {
        let handle = JobAccount {
            name: account.to_string(),
            job: job_id.to_string(),
            dispatcher,
            resolve,
            used: std::sync::Mutex::new(AccountUse::default()),
        };
        principal_of(&handle.name, &*handle.resolve).map(|_| handle)
    }

    /// The account's name, as it signs in.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The id of the job this handle acts for.
    pub fn job_id(&self) -> &str {
        &self.job
    }

    /// What the attempt did with the account so far.
    pub fn used(&self) -> AccountUse {
        self.used.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Call `command` (`model.command`) as the account, with `input`, as [`Dispatcher::call`] on
    /// the REST surface answers it. An account that cannot act any more is refused
    /// (`CallError::Forbidden`) and ends the attempt; one that could not be read is refused with
    /// `storage_busy` and the handler may retry.
    pub fn call(&self, command: &str, input: &Value) -> Result<Response, CallError> {
        let mut used = self.used.lock().unwrap_or_else(|p| p.into_inner());
        used.calls = used.calls.saturating_add(1);
        if used.lost.is_some() {
            used.refused = used.refused.saturating_add(1);
            return Err(CallError::Forbidden(command.to_string()));
        }
        drop(used);
        let p = match principal_of(&self.name, &*self.resolve) {
            Ok(p) => p,
            Err((class, why)) => {
                let mut used = self.used.lock().unwrap_or_else(|p| p.into_inner());
                used.refused = used.refused.saturating_add(1);
                return Err(match class {
                    RetryClass::Permanent => {
                        used.lost = Some(why);
                        CallError::Forbidden(command.to_string())
                    }
                    _ => CallError::Handler(format!("storage_busy: {why}")),
                });
            }
        };
        let mut wctx = obop_storage::WriteCtx::new(&self.name, "job", command);
        wctx.via.request_id = Some(format!("job:{}", self.job));
        let scope = obop_storage::ctx::scope(wctx);
        let answer = self.dispatcher.call(
            obop_commands::Surface::Rest,
            &p,
            &mut obop_commands::Vault::new(),
            command,
            input,
        );
        drop(scope);
        if answer.is_err() {
            let mut used = self.used.lock().unwrap_or_else(|p| p.into_inner());
            used.refused = used.refused.saturating_add(1);
        }
        answer
    }
}

/// What a native module is handed to register itself and to seed demo data. New members are added
/// as the API grows (the type is `#[non_exhaustive]`, so a customer crate reads fields and never
/// builds one except through [`Ctx::new`]).
///
/// A handler that is registered on `dispatcher` must not keep an `Arc` of it: the dispatcher holds
/// the handler, so that is a cycle and the instance is never released. Keep a `Weak` (the
/// connectors runtime does).
#[non_exhaustive]
pub struct Ctx {
    pub dispatcher: Arc<Dispatcher>,
    pub store: Store,
    /// The connectors runtime (D54): the egress policy, sealed connections, webhooks.
    pub connectors: Arc<Connectors>,
    /// The module's own SQL (D99): `Some` for a module that declares SQL
    /// ([`NativeModule::declares_sql`]) in an app that is connected to its database, `None` for
    /// every other module and in an app that is only inspected (`obop modules check`, `openapi`,
    /// `modules labels`), which opens no database. A module's `register` must not need it to
    /// describe itself.
    pub sql: Option<ModuleSql>,
    /// The module's jobs (D100 Decision 12): enqueue into its own queues with an idempotency key,
    /// read its jobs, queues, schedules and the last done run per queue and kind. `Some` for every
    /// native module that is on (the calls answer that the job store is not started until a
    /// process attaches one), `None` in a context made with [`Ctx::new`] alone. The handle reaches
    /// only the module's own namespace.
    pub jobs: Option<ModuleJobs>,
}

impl Ctx {
    /// For obop's own app and its test kit. A customer module is handed a `Ctx` and does not
    /// make one.
    pub fn new(dispatcher: Arc<Dispatcher>, store: Store, connectors: Arc<Connectors>) -> Self {
        Self {
            dispatcher,
            store,
            connectors,
            sql: None,
            jobs: None,
        }
    }

    /// The same context with the SQL handle of one module. For obop's own app.
    pub fn with_sql(mut self, sql: Option<ModuleSql>) -> Self {
        self.sql = sql;
        self
    }

    /// The same context with the jobs handle of one module. For obop's own app.
    pub fn with_jobs(mut self, jobs: Option<ModuleJobs>) -> Self {
        self.jobs = jobs;
        self
    }
}
