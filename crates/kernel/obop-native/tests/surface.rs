//! D98 C2: the native module API is small and every item of it is named here. A new public item is
//! a decision about the API of every customer build, and the version number
//! (`NATIVE_API_VERSION`) says when one is removed or changed, so adding one means editing this
//! list on purpose.

use std::path::Path;

fn source() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap()
}

#[test]
fn the_crate_root_exports_the_trait_the_context_the_version_number_and_the_sql_handle() {
    let src = source();
    let items: Vec<&str> = src
        .lines()
        .take_while(|l| !l.starts_with("#[cfg(test)]"))
        .filter(|l| l.starts_with("pub "))
        .collect();
    assert_eq!(
        items,
        [
            // D99, S3a: what a module says about each table of its schema, for backup and restore.
            "pub use obop_storage::TableClass;",
            // D99, S1: a module's own SQL.
            "pub use obop_storage::modsql::{ModuleSql, Row, ToSql};",
            // D99 Decision 5: what a module's SQL runs under.
            "pub use obop_storage::modsql::{DatabaseLocale, SqlSession};",
            // D99, S2: a module's SQL migration steps.
            "pub use obop_migrate::{Class as StepClass, ModuleMigration, SqlKind};",
            // D99 Decision 17: reads between modules.
            "pub use obop_storage::modlink::{SqlExport, SqlImport};",
            // D99 Decision 16: erasing a person from a module's own tables.
            "pub use obop_storage::moderase::{EraseTx, PersonTable};",
            // D99 Decision 18: the typed layout of a model (D104), declared from Rust.
            "pub use obop_storage::typed::{",
            // D99 Decision 18: reads of the module's own typed models.
            "pub use obop_storage::modread::SqlRead;",
            // D100 Decision 12: a module's jobs (one `pub use` over several lines).
            "pub use obop_jobs::{",
            "pub use obop_types::NATIVE_API_VERSION;",
            "pub trait NativeModule: Send + Sync + 'static {",
            // D100 Decision 12: one job handler of a module.
            "pub struct JobHandler {",
            // D100 Decision 13: the account a handler acts as, and what an attempt did with it.
            "pub struct JobAccount {",
            "pub struct AccountUse {",
            "pub struct Ctx {",
        ]
    );
    assert!(!src.contains("#[macro_export]"), "an exported macro");
}

/// The names inside the braces of `pub use obop_storage::typed::{...}` are part of the native API:
/// the shape of these types is owned by `obop-storage`, and a customer crate declares its typed
/// models with them. A name added or removed is a decision about the API, so it is listed here.
#[test]
fn the_names_of_the_typed_layout_are_pinned() {
    let src = source();
    let start = src
        .find("pub use obop_storage::typed::{")
        .expect("the re-export of the typed layout");
    let inner = &src[start + "pub use obop_storage::typed::{".len()..];
    let inner = &inner[..inner.find("};").expect("the end of the list")];
    let names: Vec<&str> = inner
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    assert_eq!(
        names,
        [
            "DefaultForm",
            "EnumDef",
            "Gen",
            "IdDefault",
            "IdType",
            "Identity",
            "PgType",
            "TypedField",
            "TypedSpec",
        ]
    );
}

#[test]
fn the_trait_has_sixteen_methods_and_only_the_last_thirteen_have_a_default() {
    let src = source();
    let methods: Vec<&str> = src
        .lines()
        .filter(|l| l.starts_with("    fn "))
        .map(str::trim)
        .collect();
    assert_eq!(
        methods,
        [
            "fn native_api(&self) -> u32;",
            "fn module(&self) -> Module;",
            "fn register(&self, ctx: &Ctx);",
            // Added with D99, S1: a default, so a module written before it compiles unchanged and
            // the native API number does not move.
            "fn declares_sql(&self) -> bool {",
            // Added with the session settings of D99 Decision 5: a default too.
            "fn sql_session(&self) -> SqlSession {",
            // Added with D99, S2: a default too.
            "fn migrations(&self) -> Vec<ModuleMigration> {",
            // Added with D99, S3a: a default too (every table is Authoritative unless it says
            // otherwise).
            "fn sql_table_classes(&self) -> Vec<(&'static str, TableClass)> {",
            // Added with D99 Decision 17: a default too (no exports and no imports).
            "fn sql_exports(&self) -> Vec<SqlExport> {",
            "fn sql_imports(&self) -> Vec<SqlImport> {",
            // Added with D99 Decision 16 (erasing a person): defaults too (holds nothing, no
            // tables, and a hook that refuses until the module writes one).
            "fn holds_personal_data(&self) -> bool {",
            "fn person_tables(&self) -> Vec<PersonTable> {",
            "fn erase_sql(&self, tx: &mut EraseTx<'_>, table: &str) -> Result<u64, String> {",
            // Added with D99 Decision 18: a default too (no reads), so the number stays 1.
            "fn sql_reads(&self) -> Vec<SqlRead> {",
            // Added with D100 Decision 12 (J04): defaults too (no handler and no schedule), so a
            // module written before them compiles unchanged and the number does not move.
            "fn job_handlers(&self) -> Vec<JobHandler> {",
            "fn schedules(&self) -> Vec<NewSchedule> {",
            "fn seed_demo(&self, _ctx: &Ctx) {}",
        ]
    );
}

/// The names a module's jobs are made of (D100 Decision 12), read from the one `pub use` of
/// `obop_jobs`: the list is part of the native API, so a name added is an edit here on purpose and
/// a name removed bumps the number.
#[test]
fn the_job_types_of_the_native_api_are_these() {
    let src = source();
    let start = src
        .find("pub use obop_jobs::{")
        .expect("the re-export of the job types");
    let end = start + src[start..].find("};").expect("its end");
    let names: Vec<&str> = src[start + "pub use obop_jobs::{".len()..end]
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect();
    assert_eq!(
        names,
        [
            "Backoff",
            "Claim",
            "Enqueued",
            "Fire",
            "FireOutcome",
            "HandlerCtx",
            "Job",
            "JobError",
            "Missed",
            "ModuleJobs",
            "NewJob",
            "NewSchedule",
            "Outcome",
            "QueueStats",
            "RetryClass",
            "Run",
            "Schedule",
            "State",
        ]
    );
}

/// The methods of the context's jobs handle and of a job handler, as a module calls them. Their
/// types are pinned by compiling this.
#[test]
fn a_module_names_its_jobs_through_this_crate_alone() {
    use obop_native::{HandlerCtx, JobHandler, ModuleJobs, NewJob, NewSchedule, Outcome};
    fn _calls(jobs: &ModuleJobs) {
        let _ = jobs.enqueue(NewJob::new("m", "k", Default::default()).key("once"));
        let _ = jobs.job("id");
        let _ = jobs.history("id");
        let _ = jobs.jobs("m", None, 10);
        let _ = jobs.last_done("m", "k");
        let _ = jobs.queues();
        let _ = jobs.schedules();
        let _ = jobs.fires("m.daily", 10);
        let _: &str = jobs.module();
        let _: bool = jobs.owns_queue("m");
    }
    let h = JobHandler::new("m", "k", |_ctx, job: &HandlerCtx<'_>| {
        if job.lease_lost() || job.stopping() {
            return Outcome::retriable("stopped");
        }
        let _ = (job.job(), job.payload(), job.claim());
        Outcome::Done
    })
    .on_panic(obop_native::RetryClass::Permanent);
    assert_eq!((h.queue(), h.kind()), ("m", "k"));
    assert_eq!(h.panic_class(), obop_native::RetryClass::Permanent);
    assert_eq!(h.account(), None);
    // D100 Decision 13: a handler that acts as an account, and the handle it is given.
    let acting = JobHandler::acting_as(
        "m",
        "publish",
        "m-loader",
        |_ctx, _job, account: &obop_native::JobAccount| {
            let _: &str = account.name();
            let _: &str = account.job_id();
            let answer: Result<obop_commands::Response, obop_commands::CallError> =
                account.call("m_model.bulk_upsert", &obop_commands::Value::Null);
            let used: obop_native::AccountUse = account.used();
            let _ = (answer, used.calls, used.refused, used.lost);
            Outcome::Done
        },
    );
    assert_eq!(acting.account(), Some("m-loader"));
    let s = NewSchedule::new("m.daily", "m", "k", "0 6 * * *")
        .zone("Europe/Stockholm")
        .missed(obop_native::Missed::CatchUp);
    assert_eq!(s.queue, "m");
}

#[test]
fn the_number_starts_at_one() {
    // The first version of the API. A change of this value is a bump: see the doc comment of the
    // constant, and the record D98, Decision 6.
    assert_eq!(obop_native::NATIVE_API_VERSION, 1);
}

/// A public function of an `impl` block, by its first line: `pub fn`, and also `pub const fn`,
/// `pub async fn` and the like.
fn is_public_method(line: &str) -> bool {
    line.strip_prefix("    pub ")
        .and_then(|rest| rest.split_once('('))
        .is_some_and(|(head, _)| head.split_whitespace().any(|w| w == "fn"))
}

#[test]
fn the_scan_of_the_build_sees_every_kind_of_public_method() {
    for line in [
        "    pub fn a(self) -> Self {",
        "    pub const fn b() -> Self {",
        "    pub async fn c(&self) {",
        "    pub const async fn d() {}",
        "    pub fn e<T: Fn(u32)>(t: T) {",
    ] {
        assert!(is_public_method(line), "{line}");
    }
    for line in [
        "    pub(crate) fn f(&self) {",
        "    fn g(&self) {",
        "pub fn h() {",
        "        pub fn nested() {}",
        "    pub field: Option<Box<dyn Fn(u32)>>,",
    ] {
        assert!(!is_public_method(line), "{line}");
    }
}

/// The builder of a customer build is part of the native API (D98 Decision 6): every public
/// method of `obop::Build` is listed here by its signature. A new one is an edit of this list on
/// purpose; a removed one, or a changed signature or meaning, bumps `NATIVE_API_VERSION`.
/// `with_optional_modules` (D98 C3) is in the list by the owner's ruling of 2026-12-02 (OR-49).
/// The file is read from the sibling crate, because `obop-native` cannot depend on `obop`.
#[test]
fn the_public_methods_of_the_build_are_part_of_the_native_api() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../obop/src/build.rs");
    let src = std::fs::read_to_string(&path).unwrap();
    let methods: Vec<&str> = src
        .lines()
        .take_while(|l| !l.starts_with("#[cfg(test)]"))
        .filter(|l| is_public_method(l))
        .map(str::trim)
        .collect();
    assert_eq!(
        methods,
        [
            "pub fn stock() -> Self {",
            "pub fn module(mut self, module: impl NativeModule) -> Self {",
            "pub fn optional(mut self, module: impl NativeModule) -> Self {",
            "pub fn with_optional_modules(mut self, list: &str) -> Self {",
            "pub fn identity(mut self, name: &str, revision: &str) -> Self {",
            "pub fn module_sql(mut self, config: ModuleSqlConfig) -> Self {",
            "pub fn route_tree(mut self, tree: RouteTree) -> Self {",
            "pub fn provider(mut self, provider: Provider) -> Self {",
            "pub fn is_stock(&self) -> bool {",
        ]
    );
}
