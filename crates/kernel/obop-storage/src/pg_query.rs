//! The PostgreSQL side of the query pushdown (D76): run what `pg_sql` emits for a [`QuerySpec`].
//!
//! Every `query` runs in one repeatable-read, read-only transaction (`PgPool::read_tx`, the time
//! limit of a list), so the rows and the count see one snapshot; `scan_query` streams through a
//! portal in the long-read lane like `Backend::scan`. Both set `plan_cache_mode` to
//! `force_custom_plan` with `SET LOCAL` only, which is safe behind a pooler in transaction mode:
//! the plan is made for the values, which a statement that is the same text for every value
//! needs.
//!
//! Errors: a data exception of the server (SQLSTATE class 22) is `Ok(None)`, and the caller runs
//! the oracle, unless the spec is strict (the tests). A cancelled statement (57014) is the
//! storage timeout of D74 and a broken connection the storage fault it always was. Every other
//! server error is answered "query failed" with its SQLSTATE: the message of a PostgreSQL error
//! can quote data, so its first 200 characters are logged on the server and never returned.

use crate::pg::Pg;
use crate::pgpool::{Class, PErr, PR, connection_failed};
use crate::spec::{
    AggGroup, AggPage, AggSpec, Cell, Col, CollName, CollTag, CollationProbe, Ident, Page, Pred,
    QueryCaps, QuerySpec, Slot, TextAnswer, TextAsk, Total, Vals,
};
use crate::{Ddl, Fields, J, Result, keyexpr, schema};
use obop_storage_query::pg_sql::{self, Param, Statement};
use postgres::Transaction;
use postgres::error::SqlState;
use postgres::types::ToSql;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Rows fetched at a time by a streaming query.
const SCAN_CHUNK: i32 = 500;

static DATA_EXCEPTIONS: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);

/// Queries that the database answered with a data exception (SQLSTATE class 22) since the process
/// started: each one fell back to the in-memory evaluator, or failed when strict.
pub fn data_exceptions() -> u64 {
    DATA_EXCEPTIONS.load(Relaxed)
}

/// Queries that failed with any other server error since the process started.
pub fn failed_queries() -> u64 {
    FAILED.load(Relaxed)
}

/// What one process knows about the query support of its database.
pub(crate) struct State {
    ddl: Ddl,
    caps: RwLock<QueryCaps>,
}

impl State {
    pub(crate) fn new(ddl: Ddl) -> State {
        State {
            ddl,
            caps: RwLock::new(QueryCaps {
                pushdown: true,
                ..QueryCaps::default()
            }),
        }
    }

    pub(crate) fn caps(&self) -> QueryCaps {
        self.caps.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The parameters as the driver takes them.
pub(crate) fn boxed(params: &[Param]) -> Vec<Box<dyn ToSql + Sync>> {
    params
        .iter()
        .map(|p| -> Box<dyn ToSql + Sync> {
            match p {
                Param::Text(t) => Box::new(t.clone()),
                Param::Int(i) => Box::new(*i),
                Param::Bool(b) => Box::new(*b),
                Param::Texts(t) => Box::new(t.clone()),
                Param::Ints(t) => Box::new(t.clone()),
                Param::Bools(t) => Box::new(t.clone()),
                Param::OptInt(o) => Box::new(*o),
            }
        })
        .collect()
}

/// What a failed statement means for the caller.
enum Failure {
    /// A data exception: the caller may run the oracle.
    DataException(String),
    Error(PErr),
}

fn classify(e: postgres::Error) -> Failure {
    let Some(db) = e.as_db_error() else {
        // A driver error (a parameter that does not serialise): no server text, nothing quoted.
        return Failure::Error(PErr::Pg(e));
    };
    let code = db.code().code().to_string();
    if code.starts_with("22") {
        DATA_EXCEPTIONS.fetch_add(1, Relaxed);
        return Failure::DataException(code);
    }
    if db.code() == &SqlState::QUERY_CANCELED || connection_failed(&e) {
        // The storage timeout and the broken connection keep their meaning (D74).
        return Failure::Error(PErr::Pg(e));
    }
    FAILED.fetch_add(1, Relaxed);
    let message: String = db.message().chars().take(200).collect();
    eprintln!("query pushdown: the database refused a query (SQLSTATE {code}): {message}");
    Failure::Error(PErr::Msg(format!("query failed (SQLSTATE {code})")))
}

fn strict_error(code: &str) -> PErr {
    PErr::Msg(format!(
        "query failed: the database raised a data exception (SQLSTATE {code}), and the query is \
         strict (OBOP_QUERY_STRICT)"
    ))
}

fn rows_of(rows: Vec<postgres::Row>) -> PR<Vec<(String, Fields)>> {
    rows.into_iter()
        .map(|r| {
            Ok((
                r.get::<_, String>(0),
                crate::pg::pg_fields(r.get::<_, J>(1))?,
            ))
        })
        .collect()
}

/// The statement a test asked to run instead; never one outside tests.
#[cfg(test)]
fn fault() -> Option<&'static str> {
    fault::FAULT.with(|f| f.get())
}

#[cfg(not(test))]
fn fault() -> Option<&'static str> {
    None
}

/// The text to send: the emitted statement, or in a test the fault it asked for.
fn sql_of(sql: &str) -> &str {
    fault().unwrap_or(sql)
}

fn run(
    tx: &mut Transaction<'_>,
    st: &Statement,
) -> std::result::Result<Vec<postgres::Row>, Failure> {
    if let Some(f) = fault() {
        return tx.query(f, &[]).map_err(classify);
    }
    let params = boxed(&st.params);
    let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|b| b.as_ref()).collect();
    tx.query(&st.sql, &refs).map_err(classify)
}

/// The settings of a pushed-down statement, in its own transaction only.
const LOCAL_SETTINGS: &str = "SET LOCAL plan_cache_mode = force_custom_plan";

/// The rows a statement answers, or the reason the call is not answered here.
fn rows_run(
    tx: &mut Transaction<'_>,
    st: &Statement,
    strict: bool,
) -> std::result::Result<Option<Vec<(String, Fields)>>, PErr> {
    match run(tx, st) {
        Ok(r) => Ok(Some(rows_of(r)?)),
        Err(Failure::DataException(code)) if strict => Err(strict_error(&code)),
        Err(Failure::DataException(_)) => Ok(None),
        Err(Failure::Error(e)) => Err(e),
    }
}

/// The planner's estimate of the rows a statement of [`pg_sql::Emitted::estimate`] would
/// return (`Plan Rows` of the top node).
fn estimate_of(
    tx: &mut Transaction<'_>,
    st: &Statement,
    strict: bool,
) -> std::result::Result<Option<u64>, PErr> {
    match run(tx, st) {
        Ok(r) => {
            let plan: J = r.first().map(|row| row.get::<_, J>(0)).unwrap_or(J::Null);
            let n = plan
                .pointer("/0/Plan/Plan Rows")
                .and_then(J::as_f64)
                .unwrap_or(0.0);
            Ok(Some(if n.is_finite() && n > 0.0 {
                n as u64
            } else {
                0
            }))
        }
        Err(Failure::DataException(code)) if strict => Err(strict_error(&code)),
        Err(Failure::DataException(_)) => Ok(None),
        Err(Failure::Error(e)) => Err(e),
    }
}

/// The total a spec asks for, from the statements of its emission: `None` when the database
/// raised a data exception (the call is not answered here). `derived` is a count the page
/// itself gave.
fn total_of(
    tx: &mut Transaction<'_>,
    spec: &QuerySpec,
    emitted: &pg_sql::Emitted,
    derived: Option<u64>,
) -> std::result::Result<Option<(Option<u64>, bool)>, PErr> {
    let strict = spec.strict;
    let count =
        |tx: &mut Transaction<'_>, st: &Statement| -> std::result::Result<Option<u64>, PErr> {
            match run(tx, st) {
                Ok(r) => Ok(Some(
                    r.first()
                        .map(|row| row.get::<_, i64>(0))
                        .unwrap_or(0)
                        .max(0) as u64,
                )),
                Err(Failure::DataException(code)) if strict => Err(strict_error(&code)),
                Err(Failure::DataException(_)) => Ok(None),
                Err(Failure::Error(e)) => Err(e),
            }
        };
    Ok(match (&spec.total, &emitted.count, &emitted.estimate) {
        (Total::Skip, ..) => Some((None, false)),
        (Total::Estimate, _, Some(est)) => estimate_of(tx, est, strict)?.map(|n| (Some(n), true)),
        (Total::Capped(n), Some(c), Some(est)) => match count(tx, c)? {
            None => None,
            Some(got) if got <= *n => Some((Some(got), false)),
            // More than the bound matched: the count stopped at `bound + 1`, the planner says
            // how many there are, and the answer is never below what was counted.
            Some(got) => estimate_of(tx, est, strict)?.map(|e| (Some(e.max(got)), true)),
        },
        (_, Some(_), _) if derived.is_some() => Some((derived, false)),
        (_, Some(c), _) => count(tx, c)?.map(|n| (Some(n), false)),
        (_, None, _) => Some((None, false)),
    })
}

/// `Backend::query` on PostgreSQL.
pub(crate) fn query(pg: &Pg, spec: &QuerySpec) -> Result<Option<Page>> {
    let layouts = crate::pg_typed::PgLayouts::new(pg.typed.all());
    if let Some(bound) = &spec.after {
        return query_after(pg, spec, bound, &layouts);
    }
    let emitted = pg_sql::emit(spec, &layouts)?;
    let strict = spec.strict;
    pg.main.read_tx(Class::List, |tx| {
        tx.batch_execute(LOCAL_SETTINGS)?;
        let Some(mut rows) = rows_run(tx, &emitted.rows, strict)? else {
            return Ok(None);
        };
        let mut overflow = false;
        if let Some(cap) = spec.cap
            && rows.len() as u64 > cap
        {
            overflow = true;
            rows.truncate(usize::try_from(cap).unwrap_or(usize::MAX));
        }
        let n = rows.len() as u64;
        // The page says the total when it ends before the end of what was asked for.
        let short = emitted.fetch.is_none_or(|f| n < f);
        let derived =
            matches!(spec.total, Total::Exact) && !overflow && short && (n > 0 || spec.offset == 0);
        let Some((total, estimate)) =
            total_of(tx, spec, &emitted, derived.then_some(spec.offset + n))?
        else {
            return Ok(None);
        };
        Ok(Some(Page {
            last: rows.last().map(|(id, _)| id.clone()),
            rows,
            total,
            total_is_estimate: estimate,
            overflow,
        }))
    })
}

/// A spec with a keyset bound (D78 Decision 6): one statement per arm, each with the full
/// `ORDER BY` and a `LIMIT` of what remains, until the page holds what the spec asks for; all in
/// one snapshot, with the total the spec asks for.
fn query_after(
    pg: &Pg,
    spec: &QuerySpec,
    bound: &crate::keyset::Bound,
    layouts: &dyn pg_sql::Layouts,
) -> Result<Option<Page>> {
    let want = spec.limit.ok_or("a keyset page needs a limit")?;
    if spec.offset != 0 {
        return Err("a keyset page has no offset".into());
    }
    let mut plain = spec.clone();
    plain.after = None;
    let counted = pg_sql::emit(&plain, layouts)?;
    let mut statements = Vec::new();
    for arm in crate::keyset::arms(&spec.order, bound)? {
        let mut sub = plain.clone();
        sub.filter = Pred::and(vec![spec.filter.clone(), arm.pred(&spec.order, bound)?]);
        sub.total = Total::Skip;
        sub.cap = None;
        statements.push(pg_sql::emit(&sub, layouts)?);
    }
    let strict = spec.strict;
    pg.main.read_tx(Class::List, |tx| {
        tx.batch_execute(LOCAL_SETTINGS)?;
        let mut rows: Vec<(String, Fields)> = Vec::new();
        for e in &statements {
            let remaining = want.saturating_sub(rows.len() as u64);
            if remaining == 0 {
                break;
            }
            let st = e.rows_limited(remaining).map_err(PErr::Msg)?;
            let Some(more) = rows_run(tx, &st, strict)? else {
                return Ok(None);
            };
            rows.extend(more);
        }
        let Some((total, estimate)) = total_of(tx, spec, &counted, None)? else {
            return Ok(None);
        };
        Ok(Some(Page {
            last: rows.last().map(|(id, _)| id.clone()),
            rows,
            total,
            total_is_estimate: estimate,
            overflow: false,
        }))
    })
}

/// The names among `names` that `pg_timezone_names` does not list.
fn missing_zones(tx: &mut Transaction<'_>, names: &[String]) -> PR<Vec<String>> {
    let mut names = names.to_vec();
    names.sort();
    names.dedup();
    let known: Vec<String> = tx
        .query(
            "SELECT name::text FROM pg_timezone_names WHERE name = ANY($1::text[])",
            &[&names],
        )?
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect();
    Ok(names.into_iter().filter(|n| !known.contains(n)).collect())
}

/// `Backend::unknown_time_zones` on PostgreSQL.
pub(crate) fn unknown_time_zones(pg: &Pg, names: &[String]) -> Result<Vec<String>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    pg.main.read_tx(Class::Point, |tx| missing_zones(tx, names))
}

/// A cell of an answer row as its column's type says.
fn cell_of(row: &postgres::Row, i: usize, ty: pg_sql::Out) -> Result<Cell> {
    let bad = |e: postgres::Error| format!("the database's answer could not be read: {e}");
    Ok(match ty {
        pg_sql::Out::Int => row
            .try_get::<_, Option<i64>>(i)
            .map_err(bad)?
            .map_or(Cell::Null, Cell::Int),
        pg_sql::Out::Bool => row
            .try_get::<_, Option<bool>>(i)
            .map_err(bad)?
            .map_or(Cell::Null, Cell::Bool),
        pg_sql::Out::Text => row
            .try_get::<_, Option<String>>(i)
            .map_err(bad)?
            .map_or(Cell::Null, Cell::Text),
    })
}

/// `Backend::aggregate_query` on PostgreSQL (D105): one `GROUP BY` statement in one
/// repeatable-read, read-only transaction. A time zone that the database does not know is an
/// error that names it, never an answer from obop's own copy of the zone data.
pub(crate) fn aggregate_query(pg: &Pg, spec: &AggSpec) -> Result<Option<AggPage>> {
    let layouts = crate::pg_typed::PgLayouts::new(pg.typed.all());
    let emitted = pg_sql::emit_aggregate(spec, &layouts)?;
    let strict = spec.query.strict;
    let nk = emitted.keys.len();
    let nm = emitted.measures.len();
    let max = usize::try_from(spec.max_groups).unwrap_or(usize::MAX);
    pg.main.read_tx(Class::Aggregate, |tx| {
        tx.batch_execute(LOCAL_SETTINGS)?;
        if !emitted.zones.is_empty()
            && let Some(missing) = missing_zones(tx, &emitted.zones)?.first()
        {
            return Err(PErr::Msg(format!(
                "the time zone {missing:?} is not known to the database"
            )));
        }
        let rows = match run(tx, &emitted.stmt) {
            Ok(r) => r,
            Err(Failure::DataException(code)) if strict => return Err(strict_error(&code)),
            Err(Failure::DataException(_)) => return Ok(None),
            Err(Failure::Error(e)) => return Err(e),
        };
        if rows.len() > max {
            return Ok(Some(AggPage {
                overflow: true,
                ..AggPage::default()
            }));
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut total = 0u64;
        for row in &rows {
            let mut keys = Vec::with_capacity(nk);
            for (i, ty) in emitted.keys.iter().enumerate() {
                keys.push(cell_of(row, i, *ty)?);
            }
            let count: i64 = row
                .try_get(nk)
                .map_err(|e| PErr::Msg(format!("the database's answer could not be read: {e}")))?;
            let mut measures = Vec::with_capacity(nm);
            for (i, ty) in emitted.measures.iter().enumerate() {
                measures.push(cell_of(row, nk + 1 + i, *ty)?);
            }
            total = row
                .try_get::<_, Option<i64>>(nk + 1 + nm)
                .map_err(|e| PErr::Msg(format!("the database's answer could not be read: {e}")))?
                .unwrap_or(0)
                .max(0) as u64;
            groups.push(AggGroup {
                keys,
                count,
                measures,
            });
        }
        Ok(Some(AggPage {
            groups,
            total,
            overflow: false,
        }))
    })
}

/// `Backend::scan_query` on PostgreSQL.
pub(crate) fn scan_query(
    pg: &Pg,
    spec: &QuerySpec,
    visit: &mut dyn FnMut(&str, &Fields) -> Result<bool>,
) -> Result<bool> {
    let st = pg_sql::emit_scan(spec, &crate::pg_typed::PgLayouts::new(pg.typed.all()))?;
    let strict = spec.strict;
    pg.main.snapshot(Class::Aggregate, |tx| {
        tx.batch_execute(LOCAL_SETTINGS)?;
        let params = boxed(&st.params);
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|b| b.as_ref()).collect();
        let started = |e: postgres::Error, visited: bool| -> PR<bool> {
            match classify(e) {
                Failure::DataException(code) if strict || visited => Err(strict_error(&code)),
                Failure::DataException(_) => Ok(false),
                Failure::Error(e) => Err(e),
            }
        };
        let sql = sql_of(&st.sql);
        let faulted = sql != st.sql;
        let stmt = match tx.prepare(sql) {
            Ok(s) => s,
            Err(e) => return started(e, false),
        };
        let none: Vec<&(dyn ToSql + Sync)> = Vec::new();
        let portal = match tx.bind(&stmt, if faulted { &none } else { &refs }) {
            Ok(p) => p,
            Err(e) => return started(e, false),
        };
        let mut visited = false;
        loop {
            let rows = match tx.query_portal(&portal, SCAN_CHUNK) {
                Ok(r) => r,
                Err(e) => return started(e, visited),
            };
            let n = rows.len();
            for r in rows {
                visited = true;
                let id: String = r.get(0);
                if !visit(&id, &crate::pg::pg_fields(r.get::<_, J>(1))?)? {
                    return Ok(true);
                }
            }
            if n < SCAN_CHUNK as usize {
                return Ok(true);
            }
        }
    })
}

/// `Backend::find_in` on PostgreSQL: one statement over the values (`= ANY` of one array
/// parameter), in insertion order, with the limit in the database.
pub(crate) fn find_in(
    pg: &Pg,
    model: &str,
    field: &str,
    values: &[String],
    limit: usize,
) -> Result<Option<Vec<(String, Fields)>>> {
    let (Ok(m), Ok(f)) = (Ident::new(model), Ident::new(field)) else {
        return Ok(None);
    };
    // A NUL cannot be stored in PostgreSQL text, so it matches nothing (and cannot be bound).
    let values: Vec<String> = values
        .iter()
        .filter(|v| !v.contains('\0'))
        .cloned()
        .collect();
    if values.is_empty() || limit == 0 {
        return Ok(Some(Vec::new()));
    }
    let mut spec = QuerySpec::new(m);
    spec.filter = Pred::In {
        col: Col::Field {
            slot: Slot::Str,
            field: f,
        },
        vals: Vals::Text(values),
    };
    spec.limit = Some(limit as u64);
    spec.total = Total::Skip;
    Ok(query(pg, &spec)?.map(|p| p.rows))
}

/// Does the collation of the database's text rules exist, and is it deterministic? A
/// nondeterministic collation (one that calls different strings equal) is refused: equality,
/// `in` and the tie between two keys would then differ from byte equality, which the in-memory
/// side of the rules and the record id as the last key assume. What the collation is gets logged
/// once, so an operator can see which rules the instance follows.
fn database_collation(c: &mut postgres::Client, coll: &CollName) -> PR<bool> {
    let row = c.query_opt(
        "SELECT k.collisdeterministic, k.collprovider::text, \
                CASE WHEN k.collname = 'default' THEN d.datcollate::text \
                     ELSE coalesce(k.collcollate, '')::text END, \
                coalesce(pg_collation_actual_version(k.oid), '') \
         FROM pg_collation k, pg_database d \
         WHERE k.oid = to_regcollation($1) AND d.datname = current_database()",
        &[&coll.sql()],
    )?;
    let Some(row) = row else {
        eprintln!(
            "query pushdown: the collation {} of OBOP_QUERY_COLLATION does not exist in this \
             database; text is not compared in the database",
            coll.sql()
        );
        return Ok(false);
    };
    let (deterministic, provider, locale, version): (bool, String, String, String) =
        (row.get(0), row.get(1), row.get(2), row.get(3));
    if deterministic {
        eprintln!(
            "query pushdown: text follows the collation {} of the database (provider {provider}, \
             locale {locale:?}, version {version:?})",
            coll.sql()
        );
    } else {
        eprintln!(
            "query pushdown: the collation {} of OBOP_QUERY_COLLATION is not deterministic; \
             text is not compared in the database",
            coll.sql()
        );
    }
    Ok(deterministic)
}

/// `Backend::text_answers` on PostgreSQL: the rank of each string in the order of the collation
/// (`dense_rank`, from 0, over one array parameter) and, per needle, the database's `ILIKE` of
/// each string, in one repeatable-read transaction. The statements are the same text for every
/// value; the collation name is checked and quoted.
pub(crate) fn text_answers(pg: &Pg, ask: &TextAsk) -> Result<Option<TextAnswer>> {
    let Some(coll) = &ask.coll else {
        return Ok(None);
    };
    // PostgreSQL text cannot hold a NUL; no stored value has one.
    let has_nul = ask.rank.iter().any(|s| s.contains('\0'))
        || ask
            .contains
            .iter()
            .any(|(n, h)| n.contains('\0') || h.iter().any(|s| s.contains('\0')));
    if has_nul {
        return Err("text with a NUL character cannot be compared by the database".into());
    }
    let rank_sql = format!(
        "SELECT o, dense_rank() OVER (ORDER BY v COLLATE {}) - 1 \
         FROM unnest($1::text[]) WITH ORDINALITY AS u(v, o)",
        coll.sql()
    );
    let like_sql = format!(
        "SELECT o, (v COLLATE {}) ILIKE $2::text \
         FROM unnest($1::text[]) WITH ORDINALITY AS u(v, o)",
        coll.sql()
    );
    let at = |o: i64, n: usize| -> PR<usize> {
        usize::try_from(o - 1)
            .ok()
            .filter(|i| *i < n)
            .ok_or_else(|| PErr::Msg("the database answered a position out of range".into()))
    };
    pg.main.read_tx(Class::List, |tx| {
        let mut rank = vec![0u64; ask.rank.len()];
        if !ask.rank.is_empty() {
            for r in tx.query(&rank_sql, &[&ask.rank])? {
                let i = at(r.get::<_, i64>(0), rank.len())?;
                rank[i] = r.get::<_, i64>(1).max(0) as u64;
            }
        }
        let mut contains = Vec::with_capacity(ask.contains.len());
        for (needle, hay) in &ask.contains {
            let mut out = vec![false; hay.len()];
            if !hay.is_empty() {
                let pattern = keyexpr::like_pattern(needle);
                let params: [&(dyn ToSql + Sync); 2] = [hay, &pattern];
                for r in tx.query(&like_sql, &params)? {
                    let i = at(r.get::<_, i64>(0), out.len())?;
                    out[i] = r.get::<_, bool>(1);
                }
            }
            contains.push(out);
        }
        Ok(Some(TextAnswer { rank, contains }))
    })
}

/// The SQL that makes the collation of `tag` in `schema` (a quoted identifier).
pub(crate) fn collation_sql(schema: &str, tag: CollTag) -> String {
    format!(
        "CREATE COLLATION IF NOT EXISTS {schema}.{} (provider = icu, locale = '{}', deterministic = true)",
        tag.collation(),
        tag.icu_locale()
    )
}

/// `Backend::ensure_query_support` on PostgreSQL.
pub(crate) fn ensure(pg: &Pg, probe: &CollationProbe) -> Result<QueryCaps> {
    let ddl = pg.query.ddl;
    let caps = pg.main.run(Class::Batch, |c| {
        let lower = c
            .query_opt(
                "SELECT 1 FROM pg_collation WHERE collname = 'und-x-icu'",
                &[],
            )?
            .is_some();
        let wanted: Vec<String> = CollTag::ALL
            .iter()
            .map(|t| t.collation().to_string())
            .collect();
        let visible = |c: &mut postgres::Client| -> PR<Vec<String>> {
            Ok(c.query(
                "SELECT collname::text FROM pg_collation \
                 WHERE collname = ANY($1::text[]) AND pg_collation_is_visible(oid)",
                &[&wanted],
            )?
            .iter()
            .map(|r| r.get::<_, String>(0))
            .collect())
        };
        let mut present = visible(c)?;
        if ddl == Ddl::IfMissing && lower && present.len() < CollTag::ALL.len() {
            // ICU is there (its root collation is): make what is missing, under the schema lock
            // so that two processes do not race on the catalogue. A role that may not create
            // them leaves the tags out, which is a flag of the answer and not an error.
            let made = schema::with_lock(c, |c| {
                let schema = schema::current_schema_of(c)?;
                for tag in CollTag::ALL {
                    c.batch_execute(&collation_sql(&schema, tag))
                        .map_err(crate::pg::e)?;
                }
                Ok(())
            });
            if let Err(e) = made {
                eprintln!("query pushdown: the text-order collations could not be made: {e}");
            }
            present = visible(c)?;
        }
        let mut caps = QueryCaps {
            pushdown: true,
            lower,
            checked: true,
            ..QueryCaps::default()
        };
        for (tag, expected) in &probe.expected {
            if !present.iter().any(|n| n == tag.collation()) {
                continue;
            }
            let sql = format!(
                "SELECT s FROM unnest($1::text[]) AS t(s) ORDER BY s COLLATE {}",
                tag.collation()
            );
            let got: Vec<String> = c
                .query(&sql, &[expected])?
                .iter()
                .map(|r| r.get::<_, String>(0))
                .collect();
            if &got == expected {
                caps.collations.push(*tag);
            } else {
                let at = got
                    .iter()
                    .zip(expected)
                    .position(|(a, b)| a != b)
                    .unwrap_or(0);
                eprintln!(
                    "query pushdown: the collation {} orders the probe otherwise than the \
                     server's own collator at position {at}; text order in {} is not pushed down",
                    tag.collation(),
                    tag.tag()
                );
                caps.collations_failed.push(*tag);
            }
        }
        if let Some(coll) = &probe.database {
            caps.database = Some((coll.clone(), database_collation(c, coll)?));
        }
        Ok(caps)
    })?;
    *pg.query.caps.write().unwrap_or_else(|e| e.into_inner()) = caps.clone();
    Ok(caps)
}

/// The test seam: a statement the tests run instead of the emitted one, to make the server fail.
#[cfg(test)]
pub(crate) mod fault {
    thread_local! {
        pub(crate) static FAULT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    }
}
