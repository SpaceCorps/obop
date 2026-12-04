//! The request guard around a backend (D74): it makes the rule of [`crate::fault`] true for every
//! caller without the callers knowing.
//!
//! - Every call that changes state first asks [`fault::before_write`]: in a request scope that has
//!   already hit a storage fault the change is refused with the same fault. Callers that swallow a
//!   refused read (`.ok()`, `unwrap_or_default()`) and carry on to write what they derived from
//!   it can therefore not overwrite anything; the request ends as a 503 and changed nothing.
//! - Every change of a record that commits is reported with [`fault::wrote`], so the HTTP layer
//!   knows when a fault came too late to say "nothing was changed". Not counted: counters, the
//!   short-lived values (sessions, vaults, plans, idempotency claims), the security log and the
//!   dedup markers of webhooks. They record or protect, and a repeat does no harm. A write inside
//!   [`fault::bookkeeping`] (a compensation) undoes one counted change instead of adding one.
//! - The security log is append-only with unique ids, so appending to it is never refused for an
//!   earlier fault: the entry of a change that committed must not be lost.
//!
//! A request scope is opened by the HTTP server for each handler and by
//! `obop_commands::errors::requested`, which the command line uses for `obop call`, `obop import`,
//! `obop upload` and the lookup of the caller's token, and the stdio MCP server (`obop mcp`) for
//! each message. Outside a request scope (the connector worker, provisioning threads, and the other
//! CLI commands, such as `obop admin`, `obop sequences`, `obop modules`, `obop backup` and
//! `obop migrate`, which call the dispatcher, the backend or `Auth` directly) the guard does
//! nothing but delegate.

use crate::{
    ApplyError, Backend, Backfilled, ChangePage, ChangeQuery, ChangeRow, Chunk, CollationProbe,
    DdlLimits, Fields, HistoryQuery, HistoryStats, IndexFound, IndexOutcome, IndexSpec, J,
    LockGuard, ModuleExport, ModuleExported, ModuleLoad, ModuleTable, Op, Page, PartitionEnsured,
    QueryCaps, QuerySpec, Result, Row, RowSink, SchemaFacts, Sealer, Swap, TableFacts, TextAnswer,
    TextAsk, Track, Tracking, WriteCtx, fault,
};
use std::sync::Arc;

/// The model the security log is written to: its entries do not count as a change.
const LOG_MODEL: &str = crate::LOG_MODEL;
/// The ids of inbound webhooks already received: a marker that protects against replay.
const DEDUP_MODEL: &str = "connector_seen";

/// Does a committed change of this model count as a change of the request?
fn counts(model: &str) -> bool {
    model != LOG_MODEL && model != DEDUP_MODEL
}

pub(crate) struct Guarded {
    inner: Arc<dyn Backend>,
}

impl Guarded {
    pub(crate) fn new(inner: Arc<dyn Backend>) -> Self {
        Self { inner }
    }
}

/// Wrap `inner` so that it keeps the rule of [`crate::fault`] in request scopes.
pub fn guarded(inner: Arc<dyn Backend>) -> Arc<dyn Backend> {
    Arc::new(Guarded::new(inner))
}

fn done<T>(r: Result<T>, changed: impl FnOnce(&T) -> bool, model: &str) -> Result<T> {
    if let Ok(v) = &r
        && counts(model)
        && changed(v)
    {
        fault::wrote();
    }
    r
}

/// A short-lived value was written: not a change of a record, so it is not counted.
fn done_kv<T>(r: Result<T>) -> Result<T> {
    r
}

fn op_model(op: &Op) -> &str {
    op.model()
}

impl Backend for Guarded {
    fn insert(&self, model: &str, id: &str, fields: &Fields) -> Result<()> {
        if model != LOG_MODEL {
            fault::before_write()?;
        }
        done(self.inner.insert(model, id, fields), |_| true, model)
    }
    fn get(&self, model: &str, id: &str) -> Result<Option<Fields>> {
        self.inner.get(model, id)
    }
    fn list(&self, model: &str) -> Result<Vec<(String, Fields)>> {
        self.inner.list(model)
    }
    fn scan(
        &self,
        model: &str,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<()> {
        self.inner.scan(model, visit)
    }
    fn update(&self, model: &str, id: &str, patch: &Fields) -> Result<bool> {
        fault::before_write()?;
        done(self.inner.update(model, id, patch), |n| *n, model)
    }
    fn count(&self, model: &str) -> Result<usize> {
        self.inner.count(model)
    }
    fn delete(&self, model: &str, id: &str) -> Result<bool> {
        fault::before_write()?;
        done(self.inner.delete(model, id), |n| *n, model)
    }
    fn insert_many(&self, rows: &[(String, String, Fields)]) -> Result<()> {
        fault::before_write()?;
        let r = self.inner.insert_many(rows);
        if r.is_ok() && rows.iter().any(|(m, _, _)| counts(m)) {
            fault::wrote();
        }
        r
    }
    fn apply(&self, ops: &[Op]) -> Result<()> {
        fault::before_write()?;
        let r = self.inner.apply(ops);
        if r.is_ok() && ops.iter().any(|o| counts(op_model(o))) {
            fault::wrote();
        }
        r
    }
    fn apply_checked(&self, ops: &[Op]) -> std::result::Result<(), ApplyError> {
        fault::before_write().map_err(ApplyError::Storage)?;
        let r = self.inner.apply_checked(ops);
        if r.is_ok() && ops.iter().any(|o| counts(op_model(o))) {
            fault::wrote();
        }
        r
    }
    fn apply_ctx(&self, ctx: &WriteCtx, ops: &[Op]) -> std::result::Result<(), ApplyError> {
        fault::before_write().map_err(ApplyError::Storage)?;
        let r = self.inner.apply_ctx(ctx, ops);
        if r.is_ok() && ops.iter().any(|o| counts(op_model(o))) {
            fault::wrote();
        }
        r
    }
    fn apply_tracked(
        &self,
        ctx: &WriteCtx,
        ops: &[Op],
        tracking: &Tracking,
    ) -> std::result::Result<(), ApplyError> {
        fault::before_write().map_err(ApplyError::Storage)?;
        let r = self.inner.apply_tracked(ctx, ops, tracking);
        if r.is_ok() && ops.iter().any(|o| counts(op_model(o))) {
            fault::wrote();
        }
        r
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
        self.inner.history(q)
    }
    fn changes(&self, q: &ChangeQuery) -> Result<ChangePage> {
        self.inner.changes(q)
    }
    fn ensure_history_schema(&self) -> Result<()> {
        fault::before_write()?;
        let r = self.inner.ensure_history_schema();
        if r.is_ok() {
            fault::wrote();
        }
        r
    }
    fn history_stats(&self) -> Result<HistoryStats> {
        self.inner.history_stats()
    }
    fn history_lag_ms(&self) -> Result<Option<i64>> {
        self.inner.history_lag_ms()
    }
    fn history_ensure_partition(&self, month: &str) -> Result<PartitionEnsured> {
        fault::before_write()?;
        let r = self.inner.history_ensure_partition(month);
        if r.as_ref().is_ok_and(|p| p.created || p.moved > 0) {
            fault::wrote();
        }
        r
    }
    fn history_drop_partition(&self, month: &str, min_age_days: u32) -> Result<u64> {
        fault::before_write()?;
        let r = self.inner.history_drop_partition(month, min_age_days);
        if r.is_ok() {
            fault::wrote();
        }
        r
    }
    fn backfill_sysfields(
        &self,
        models: &[String],
        fallback_at: &str,
        batch: usize,
    ) -> Result<Backfilled> {
        fault::before_write()?;
        let r = self.inner.backfill_sysfields(models, fallback_at, batch);
        if r.as_ref().is_ok_and(|b| b.stamped > 0) {
            fault::wrote();
        }
        r
    }
    fn find(&self, model: &str, field: &str, value: &J) -> Result<Vec<(String, Fields)>> {
        self.inner.find(model, field, value)
    }
    fn find_unique(
        &self,
        model: &str,
        fields: &[&str],
        values: &[J],
    ) -> Result<Vec<(String, Fields)>> {
        self.inner.find_unique(model, fields, values)
    }
    fn find_unique_many(
        &self,
        model: &str,
        fields: &[&str],
        keys: &[Vec<J>],
    ) -> Result<Vec<(String, Fields)>> {
        self.inner.find_unique_many(model, fields, keys)
    }
    fn query_caps(&self) -> QueryCaps {
        self.inner.query_caps()
    }
    fn ensure_query_support(&self, probe: &CollationProbe) -> Result<QueryCaps> {
        self.inner.ensure_query_support(probe)
    }
    fn query(&self, spec: &QuerySpec) -> Result<Option<Page>> {
        self.inner.query(spec)
    }
    fn unknown_time_zones(&self, names: &[String]) -> Result<Option<Vec<String>>> {
        self.inner.unknown_time_zones(names)
    }
    fn aggregate_query(&self, spec: &crate::AggSpec) -> Result<Option<crate::AggPage>> {
        self.inner.aggregate_query(spec)
    }
    fn text_answers(&self, ask: &TextAsk) -> Result<Option<TextAnswer>> {
        self.inner.text_answers(ask)
    }
    fn scan_query(
        &self,
        spec: &QuerySpec,
        visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
    ) -> Result<bool> {
        self.inner.scan_query(spec, visit)
    }
    fn find_in(
        &self,
        model: &str,
        field: &str,
        values: &[String],
        limit: usize,
    ) -> Result<Vec<(String, Fields)>> {
        self.inner.find_in(model, field, values, limit)
    }
    fn unique_indexes(&self) -> Result<Vec<String>> {
        self.inner.unique_indexes()
    }
    fn drop_unique_index(&self, name: &str) -> Result<()> {
        fault::before_write()?;
        let r = self.inner.drop_unique_index(name);
        if r.is_ok() {
            fault::wrote();
        }
        r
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
    fn ensure_unique(&self, name: &str, model: &str, fields: &[&str]) -> Result<()> {
        fault::before_write()?;
        let r = self.inner.ensure_unique(name, model, fields);
        if r.is_ok() {
            fault::wrote();
        }
        r
    }
    fn layout_set(&self, spec: &crate::typed::TypedSpec, module: &str) -> Result<()> {
        self.inner.layout_set(spec, module)
    }
    fn next_key(&self, model: &str) -> Result<Option<String>> {
        self.inner.next_key(model)
    }
    fn layout_status(&self) -> Result<Vec<crate::LayoutRow>> {
        self.inner.layout_status()
    }
    fn layout_plan(
        &self,
        model: &str,
        direction: crate::LayoutDirection,
    ) -> Result<crate::LayoutPlan> {
        self.inner.layout_plan(model, direction)
    }
    fn layout_apply(&self, model: &str, opts: &crate::SwapOptions) -> Result<crate::SwapDone> {
        fault::before_write()?;
        self.inner.layout_apply(model, opts)
    }
    fn layout_revert(&self, model: &str, opts: &crate::SwapOptions) -> Result<crate::SwapDone> {
        fault::before_write()?;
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
        role: Option<&crate::ModuleRole>,
    ) -> Result<()> {
        fault::before_write()?;
        self.inner
            .module_ddl_step(schema, statements, ops, limits, role)
    }
    fn module_links_sync(&self, plan: &crate::LinkPlan, strict: bool) -> Result<crate::LinkSynced> {
        self.inner.module_links_sync(plan, strict)
    }
    fn module_links_check(&self, plan: &crate::LinkPlan, strict: bool) -> Result<Vec<String>> {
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
        session: &crate::modsql::SqlSession,
    ) -> Result<Option<&'static str>> {
        self.inner.module_unlisted_time_zone(session)
    }
    fn module_locale_problem(
        &self,
        module: &str,
        session: &crate::modsql::SqlSession,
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
        fault::before_write()?;
        done_kv(self.inner.kv_put(key, value, ttl_ms))
    }
    fn kv_put_new(&self, key: &str, value: &str, ttl_ms: Option<u64>) -> Result<bool> {
        fault::before_write()?;
        done_kv(self.inner.kv_put_new(key, value, ttl_ms))
    }
    fn kv_get(&self, key: &str) -> Result<Option<String>> {
        self.inner.kv_get(key)
    }
    fn kv_delete(&self, key: &str) -> Result<bool> {
        fault::before_write()?;
        done_kv(self.inner.kv_delete(key))
    }
    fn kv_scan(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        self.inner.kv_scan(prefix)
    }
    fn purge_expired(&self) -> Result<usize> {
        self.inner.purge_expired()
    }

    fn export(&self, batch: usize, sink: &mut RowSink<'_>) -> Result<()> {
        self.inner.export(batch, sink)
    }
    fn total(&self) -> Result<usize> {
        self.inner.total()
    }
    fn export_all(
        &self,
        batch: usize,
        modules: Option<&ModuleExport>,
        sink: &mut RowSink<'_>,
    ) -> Result<ModuleExported> {
        self.inner.export_all(batch, modules, sink)
    }
    fn module_tables(&self, schema: &str) -> Result<Vec<ModuleTable>> {
        self.inner.module_tables(schema)
    }
    fn module_wipe(&self, schema: &str, readers: &[String]) -> Result<()> {
        fault::before_write()?;
        self.inner.module_wipe(schema, readers)
    }
    fn module_load(
        &self,
        job: &ModuleLoad,
        next: &mut dyn FnMut() -> Result<Option<Chunk>>,
    ) -> Result<Vec<TableFacts>> {
        fault::before_write()?;
        self.inner.module_load(job, next)
    }

    fn swap_fields(&self, swaps: &[Swap]) -> Result<usize> {
        fault::before_write()?;
        done(self.inner.swap_fields(swaps), |n| *n > 0, "swap")
    }
    fn kv_swap(&self, key: &str, old: &str, new: &str) -> Result<bool> {
        fault::before_write()?;
        done_kv(self.inner.kv_swap(key, old, new))
    }

    fn import(
        &self,
        wipe: bool,
        next: &mut dyn FnMut() -> Result<Option<Vec<Row>>>,
    ) -> Result<usize> {
        fault::before_write()?;
        let r = self.inner.import(wipe, next);
        if r.is_ok() {
            fault::wrote();
        }
        r
    }
}
