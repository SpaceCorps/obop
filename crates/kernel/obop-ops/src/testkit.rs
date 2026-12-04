//! Test support: a backend that can be made to fail, to test what the code around it leaves
//! behind when storage fails half way.

use obop_storage::{
    ApplyError, Backend, Backfilled, ChangePage, ChangeQuery, ChangeRow, CollationProbe, DdlLimits,
    Fields, HistoryQuery, HistoryStats, IndexFound, IndexOutcome, IndexSpec, LockGuard, Op, Page,
    PartitionEnsured, QueryCaps, QuerySpec, Result, Row, RowSink, SchemaFacts, Sealer, Swap, Track,
    Tracking, WriteCtx,
};
use serde_json::Value as J;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Wraps a backend; each switch makes one kind of call fail.
pub struct Flaky {
    pub inner: Arc<dyn Backend>,
    /// `export` fails after delivering its first batch.
    pub fail_export: AtomicBool,
    /// `apply` and `apply_checked` fail (writes of the catalogue, the ledger and so on).
    pub fail_apply: AtomicBool,
    /// `kv_put_new` fails (the lease of the scheduler).
    pub fail_lease: AtomicBool,
    /// Models whose reads (`get`, `list`, `find`) are refused as a full pool refuses them.
    pub refuse_reads: std::sync::Mutex<Vec<String>>,
    /// Reads of those models to let through first (a refusal that starts at the Nth read).
    pub allow_reads: std::sync::atomic::AtomicUsize,
    /// `(model, id)` pairs whose `get` is refused, the same way (a record of a model that others
    /// read, such as the schema version beside the id of the database).
    pub refuse_gets: std::sync::Mutex<Vec<(String, String)>>,
}

impl Flaky {
    pub fn new(inner: Arc<dyn Backend>) -> Arc<Flaky> {
        Arc::new(Flaky {
            inner,
            fail_export: AtomicBool::new(false),
            fail_apply: AtomicBool::new(false),
            fail_lease: AtomicBool::new(false),
            refuse_reads: std::sync::Mutex::default(),
            allow_reads: std::sync::atomic::AtomicUsize::new(0),
            refuse_gets: std::sync::Mutex::default(),
        })
    }

    fn refused(&self, model: &str) -> Result<()> {
        if self.refuse_reads.lock().unwrap().iter().any(|m| m == model)
            && self
                .allow_reads
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_err()
        {
            return Err(obop_storage::fault::Fault::Busy
                .message("all database connections are in use, try again"));
        }
        Ok(())
    }

    pub fn set(flag: &AtomicBool, on: bool) {
        flag.store(on, Ordering::SeqCst);
    }

    fn on(flag: &AtomicBool) -> bool {
        flag.load(Ordering::SeqCst)
    }
}

impl Backend for Flaky {
    fn insert(&self, model: &str, id: &str, fields: &Fields) -> Result<()> {
        self.inner.insert(model, id, fields)
    }
    fn get(&self, model: &str, id: &str) -> Result<Option<Fields>> {
        self.refused(model)?;
        if self
            .refuse_gets
            .lock()
            .unwrap()
            .iter()
            .any(|(m, i)| m == model && i == id)
            && self
                .allow_reads
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_err()
        {
            return Err(obop_storage::fault::Fault::Busy
                .message("all database connections are in use, try again"));
        }
        self.inner.get(model, id)
    }
    fn list(&self, model: &str) -> Result<Vec<(String, Fields)>> {
        self.refused(model)?;
        self.inner.list(model)
    }
    fn update(&self, model: &str, id: &str, patch: &Fields) -> Result<bool> {
        self.inner.update(model, id, patch)
    }
    fn count(&self, model: &str) -> Result<usize> {
        self.inner.count(model)
    }
    fn delete(&self, model: &str, id: &str) -> Result<bool> {
        self.inner.delete(model, id)
    }
    fn insert_many(&self, rows: &[Row]) -> Result<()> {
        self.inner.insert_many(rows)
    }
    fn apply(&self, ops: &[Op]) -> Result<()> {
        if Self::on(&self.fail_apply) {
            return Err("disk full (simulated catalogue write failure)".into());
        }
        self.inner.apply(ops)
    }
    fn apply_checked(&self, ops: &[Op]) -> std::result::Result<(), ApplyError> {
        if Self::on(&self.fail_apply) {
            return Err(ApplyError::Storage("disk full (simulated)".into()));
        }
        self.inner.apply_checked(ops)
    }
    fn apply_ctx(&self, ctx: &WriteCtx, ops: &[Op]) -> std::result::Result<(), ApplyError> {
        if Self::on(&self.fail_apply) {
            return Err(ApplyError::Storage("disk full (simulated)".into()));
        }
        self.inner.apply_ctx(ctx, ops)
    }
    fn apply_tracked(
        &self,
        ctx: &WriteCtx,
        ops: &[Op],
        tracking: &Tracking,
    ) -> std::result::Result<(), ApplyError> {
        if Self::on(&self.fail_apply) {
            return Err(ApplyError::Storage("disk full (simulated)".into()));
        }
        self.inner.apply_tracked(ctx, ops, tracking)
    }
    fn track(&self, model: &str, how: Track) {
        self.inner.track(model, how)
    }
    fn untrack(&self, model: &str) {
        self.inner.untrack(model)
    }
    fn tracked_models(&self) -> Vec<String> {
        self.inner.tracked_models()
    }
    fn set_sealer(&self, sealer: Arc<dyn Sealer>) {
        self.inner.set_sealer(sealer)
    }
    fn sealer(&self) -> Option<Arc<dyn Sealer>> {
        self.inner.sealer()
    }
    fn history(&self, q: &HistoryQuery) -> Result<Vec<ChangeRow>> {
        self.refused(&q.model)?;
        self.inner.history(q)
    }
    fn changes(&self, q: &ChangeQuery) -> Result<ChangePage> {
        self.inner.changes(q)
    }
    fn ensure_history_schema(&self) -> Result<()> {
        self.inner.ensure_history_schema()
    }
    fn history_stats(&self) -> Result<HistoryStats> {
        self.inner.history_stats()
    }
    fn history_lag_ms(&self) -> Result<Option<i64>> {
        self.inner.history_lag_ms()
    }
    fn history_ensure_partition(&self, month: &str) -> Result<PartitionEnsured> {
        self.inner.history_ensure_partition(month)
    }
    fn history_drop_partition(&self, month: &str, min_age_days: u32) -> Result<u64> {
        self.inner.history_drop_partition(month, min_age_days)
    }
    fn backfill_sysfields(
        &self,
        models: &[String],
        fallback_at: &str,
        batch: usize,
    ) -> Result<Backfilled> {
        self.inner.backfill_sysfields(models, fallback_at, batch)
    }
    fn scan(
        &self,
        model: &str,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<()> {
        self.refused(model)?;
        self.inner.scan(model, visit)
    }
    fn ensure_unique(&self, name: &str, model: &str, fields: &[&str]) -> Result<()> {
        self.inner.ensure_unique(name, model, fields)
    }
    fn unique_indexes(&self) -> Result<Vec<String>> {
        self.inner.unique_indexes()
    }
    fn drop_unique_index(&self, name: &str) -> Result<()> {
        self.inner.drop_unique_index(name)
    }
    fn index_inventory(&self) -> Result<Vec<IndexFound>> {
        self.inner.index_inventory()
    }
    fn index_build(&self, spec: &IndexSpec, owner_db: bool) -> Result<IndexOutcome> {
        self.inner.index_build(spec, owner_db)
    }
    fn index_drop(&self, name: &str, owner_db: bool) -> Result<IndexOutcome> {
        self.inner.index_drop(name, owner_db)
    }
    fn index_analyze(&self, owner_db: bool) -> Result<()> {
        self.inner.index_analyze(owner_db)
    }
    fn find(&self, model: &str, field: &str, value: &J) -> Result<Vec<(String, Fields)>> {
        self.refused(model)?;
        self.inner.find(model, field, value)
    }
    fn query_caps(&self) -> QueryCaps {
        self.inner.query_caps()
    }
    fn ensure_query_support(&self, probe: &CollationProbe) -> Result<QueryCaps> {
        self.inner.ensure_query_support(probe)
    }
    fn query(&self, spec: &QuerySpec) -> Result<Option<Page>> {
        self.refused(spec.model.as_str())?;
        self.inner.query(spec)
    }
    fn unknown_time_zones(&self, names: &[String]) -> Result<Option<Vec<String>>> {
        self.inner.unknown_time_zones(names)
    }
    fn aggregate_query(
        &self,
        spec: &obop_storage::AggSpec,
    ) -> Result<Option<obop_storage::AggPage>> {
        self.refused(spec.query.model.as_str())?;
        self.inner.aggregate_query(spec)
    }
    fn text_answers(
        &self,
        ask: &obop_storage::TextAsk,
    ) -> Result<Option<obop_storage::TextAnswer>> {
        self.inner.text_answers(ask)
    }
    fn scan_query(
        &self,
        spec: &QuerySpec,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<bool> {
        self.refused(spec.model.as_str())?;
        self.inner.scan_query(spec, visit)
    }
    fn find_in(
        &self,
        model: &str,
        field: &str,
        values: &[String],
        limit: usize,
    ) -> Result<Vec<(String, Fields)>> {
        self.refused(model)?;
        self.inner.find_in(model, field, values, limit)
    }
    fn find_unique(
        &self,
        model: &str,
        fields: &[&str],
        values: &[J],
    ) -> Result<Vec<(String, Fields)>> {
        self.refused(model)?;
        self.inner.find_unique(model, fields, values)
    }
    fn find_unique_many(
        &self,
        model: &str,
        fields: &[&str],
        keys: &[Vec<J>],
    ) -> Result<Vec<(String, Fields)>> {
        self.refused(model)?;
        self.inner.find_unique_many(model, fields, keys)
    }
    fn layout_set(&self, spec: &obop_storage::typed::TypedSpec, module: &str) -> Result<()> {
        self.inner.layout_set(spec, module)
    }
    fn next_key(&self, model: &str) -> Result<Option<String>> {
        self.inner.next_key(model)
    }
    fn layout_status(&self) -> Result<Vec<obop_storage::LayoutRow>> {
        self.inner.layout_status()
    }
    fn layout_plan(
        &self,
        model: &str,
        direction: obop_storage::LayoutDirection,
    ) -> Result<obop_storage::LayoutPlan> {
        self.inner.layout_plan(model, direction)
    }
    fn layout_apply(
        &self,
        model: &str,
        opts: &obop_storage::SwapOptions,
    ) -> Result<obop_storage::SwapDone> {
        self.inner.layout_apply(model, opts)
    }
    fn layout_revert(
        &self,
        model: &str,
        opts: &obop_storage::SwapOptions,
    ) -> Result<obop_storage::SwapDone> {
        self.inner.layout_revert(model, opts)
    }
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn module_ddl_step(
        &self,
        schema: &str,
        statements: &[String],
        ops: &[Op],
        limits: &DdlLimits,
        role: Option<&obop_storage::ModuleRole>,
    ) -> Result<()> {
        if Self::on(&self.fail_apply) {
            return Err("disk full (simulated catalogue write failure)".into());
        }
        self.inner
            .module_ddl_step(schema, statements, ops, limits, role)
    }
    fn module_links_sync(
        &self,
        plan: &obop_storage::LinkPlan,
        strict: bool,
    ) -> Result<obop_storage::LinkSynced> {
        self.inner.module_links_sync(plan, strict)
    }
    fn module_links_check(
        &self,
        plan: &obop_storage::LinkPlan,
        strict: bool,
    ) -> Result<Vec<String>> {
        self.inner.module_links_check(plan, strict)
    }
    fn module_ddl_statement(
        &self,
        schema: &str,
        statement: &str,
        limits: &DdlLimits,
    ) -> Result<()> {
        self.inner.module_ddl_statement(schema, statement, limits)
    }
    fn module_unlisted_time_zone(
        &self,
        session: &obop_storage::modsql::SqlSession,
    ) -> Result<Option<&'static str>> {
        self.inner.module_unlisted_time_zone(session)
    }
    fn module_locale_problem(
        &self,
        module: &str,
        session: &obop_storage::modsql::SqlSession,
    ) -> Result<Option<String>> {
        self.inner.module_locale_problem(module, session)
    }
    fn module_schema_facts(
        &self,
        schema: &str,
        tables: &[String],
        group_role: Option<&str>,
    ) -> Result<SchemaFacts> {
        self.inner.module_schema_facts(schema, tables, group_role)
    }
    fn clock_micros(&self) -> Result<i64> {
        self.inner.clock_micros()
    }
    fn lock(&self, key: &str) -> Result<LockGuard> {
        self.inner.lock(key)
    }
    fn counter_add(&self, key: &str, ttl_ms: u64, extend: bool) -> Result<u64> {
        self.inner.counter_add(key, ttl_ms, extend)
    }
    fn counter_get(&self, key: &str) -> Result<u64> {
        self.inner.counter_get(key)
    }
    fn counter_ttl_ms(&self, key: &str) -> Result<Option<u64>> {
        self.inner.counter_ttl_ms(key)
    }
    fn counter_reset(&self, key: &str) -> Result<()> {
        self.inner.counter_reset(key)
    }
    fn kv_put(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<()> {
        self.inner.kv_put(key, value, ttl_ms)
    }
    fn kv_put_new(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<bool> {
        if Self::on(&self.fail_lease) {
            return Err("the lease cannot be written (simulated)".into());
        }
        self.inner.kv_put_new(key, value, ttl_ms)
    }
    fn kv_get(&self, key: &str) -> Result<Option<String>> {
        self.inner.kv_get(key)
    }
    fn kv_delete(&self, key: &str) -> Result<bool> {
        self.inner.kv_delete(key)
    }
    fn kv_scan(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        self.inner.kv_scan(prefix)
    }
    fn purge_expired(&self) -> Result<usize> {
        self.inner.purge_expired()
    }
    fn export(&self, batch: usize, sink: &mut RowSink<'_>) -> Result<()> {
        if Self::on(&self.fail_export) {
            // Deliver something first, so the writer has begun a file.
            let mut first = true;
            self.inner.export(batch, &mut |rows| {
                if first {
                    first = false;
                    sink(rows)
                } else {
                    Err("the database went away (simulated)".into())
                }
            })?;
            return Err("the database went away (simulated)".into());
        }
        self.inner.export(batch, sink)
    }
    fn export_all(
        &self,
        batch: usize,
        modules: Option<&obop_storage::ModuleExport>,
        sink: &mut RowSink<'_>,
    ) -> Result<obop_storage::ModuleExported> {
        if modules.is_none() {
            // Through `export`, so that a failure this double was told to inject still happens.
            self.export(batch, sink)?;
            return Ok(obop_storage::ModuleExported::default());
        }
        self.inner.export_all(batch, modules, sink)
    }
    fn module_tables(&self, schema: &str) -> Result<Vec<obop_storage::ModuleTable>> {
        self.inner.module_tables(schema)
    }
    fn module_wipe(&self, schema: &str, readers: &[String]) -> Result<()> {
        self.inner.module_wipe(schema, readers)
    }
    fn module_load(
        &self,
        job: &obop_storage::ModuleLoad,
        next: &mut dyn FnMut() -> Result<Option<obop_storage::Chunk>>,
    ) -> Result<Vec<obop_storage::TableFacts>> {
        self.inner.module_load(job, next)
    }
    fn total(&self) -> Result<usize> {
        self.inner.total()
    }
    fn swap_fields(&self, swaps: &[Swap]) -> Result<usize> {
        self.inner.swap_fields(swaps)
    }
    fn kv_swap(&self, key: &str, old: &str, new: &str) -> Result<bool> {
        self.inner.kv_swap(key, old, new)
    }
    fn import(
        &self,
        wipe: bool,
        next: &mut dyn FnMut() -> Result<Option<Vec<Row>>>,
    ) -> Result<usize> {
        self.inner.import(wipe, next)
    }
}
