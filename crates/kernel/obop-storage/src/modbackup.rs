//! Module tables in a backup (D99, S3a): what the export reads from a module's schema and how the
//! rows go back.
//!
//! **Export.** The records are read in one repeatable-read transaction on the main connection. At
//! its start it calls `pg_export_snapshot()`. After the records, for each module that owns SQL, a
//! connection of the module pool begins its own `REPEATABLE READ READ ONLY` transaction, runs
//! `SET TRANSACTION SNAPSHOT` with that name and then `SET LOCAL ROLE <group>`. So the module rows
//! are read at the same instant as the records and only with the module's own role: no role of
//! obop's holds a grant on a module table. While the module connection reads, the main
//! transaction is idle: its idle limit is raised for this transaction to cover the longest
//! statement the module connection may run ([`crate::modsql::SNAPSHOT_STATEMENT_MS`]), and it is
//! kept alive with a trivial query after each count and each batch.
//!
//! A backup with the module pool refuses a database that holds tables in a `mod_*` schema that no
//! module of the build owns (a module removed from the build, a schema made by hand): its rows
//! would be missing from a backup that looks complete. The same is refused without the pool.
//!
//! **Rows are opaque text.** Each row of a table is the text of its whole-row value (`w.*::text`:
//! with the `.*` the name is always the table and never a column of the same name), read with fixed output settings (`DateStyle`, `IntervalStyle`, `TimeZone`, `extra_float_digits`,
//! `bytea_output`, `lc_monetary`, `xmloption`, see [`TEXT_SETTINGS`]). It is written as the pseudo-row `{"m":
//! "sql.<schema>.<table>", "i": "<n>", "d": {"row": "<text>"}}`. The text goes back through the
//! table's own row type (`'<text>'::schema.table`), so each column is read by the input function of
//! its own type and a number, a timestamp, a byte string, an array or a JSON value comes back as it
//! was. No row passes through a JSON number in obop's code. A sequence is the pseudo-row
//! `sql.<schema>.$seq` with the sequence's name as id and `{"last": n, "called": bool}`.
//!
//! **Order.** Every line of a backup is written in a fixed order, so that a database restored from a
//! backup backs up to the same `content_sha256` ([`rows_sql`]). The rows of a table follow the
//! primary key of the table (the key columns only, not the `INCLUDE` columns of its index), so the
//! index can serve the order of a key with no collation; a key column that has a collation is
//! ordered by the bytes of its values (`COLLATE "C"`), so that the locale of a database does not
//! decide, and that order is a sort, not the index. A table with no primary key, or a key of a type this cannot order that way, follows the
//! bytes of the text of its row (`COLLATE "C"`). Rows with the same text are the same line. Without
//! this the rows came in whatever order a scan returned them, and that order is not a property of
//! the data: PostgreSQL starts the scan of a table of more than a quarter of `shared_buffers` where
//! the last scan of it reached (`synchronize_seqscans`), so a reader that stopped early (a `LIMIT`,
//! a probe, an interrupted query) moved the start of the next scan, and the same rows came back
//! rotated, in the source and in a restored copy alike, with no write in between.
//! **Cost.** A backup now sorts what the index of the key cannot serve: a table with a text key,
//! a table with no key, and a table whose rows lie far from the order of the key (the planner may
//! then read the rows by the index, at random, or sort them). Measured at 200,000 and 1,000,000
//! rows the read of a table takes between one and three times as long as before, and a sort that
//! does not fit in `work_mem` uses temporary disk of about the size of the table.
//!
//! **Digest.** For every table that is exported the export computes, in the same snapshot, the
//! row count and an md5 digest in two levels: the md5 of each row's text goes into one of 4096
//! buckets by its first three hex digits; each bucket has the md5 of its sorted row digests; the
//! digest is the md5 of the bucket digests in bucket order ([`facts_sql`]). The same rows give the
//! same digest in any order. No text the database builds is longer than a bucket's share (one text
//! for the whole table would stop at PostgreSQL's 1 GB limit, at about 33 million rows). The
//! restore computes the same on what it wrote and refuses (rolls the module's rows back) when a
//! count or a digest differs.
//!
//! **Restore.** Done on the connection of the owner role, in the order D99 decides: the records
//! (the caller, one transaction), then per module the schema (the module's steps 1 to k replayed
//! without the statements that write rows, [`Backend::module_ddl_step`]) and the rows
//! ([`Backend::module_load`], one transaction), then the grants of the module's group role (the
//! last call of the caller). `module_load` defers every foreign key for its transaction (a
//! foreign key that is not deferrable is made so inside it and made what it was before it ends),
//! switches off the module's own triggers for it, and checks the constraints before it commits.
//!
//! Not built here (S3b): chunked transactions per table and a restore that resumes after a kill.
//! A failure rolls the rows back; the schema that was replayed stays until the same restore is run
//! again with `--force`, which wipes the module's schema first.

use crate::modddl::check_schema;
use crate::modsql::ModuleSqlPool;
use crate::pgpool::{PErr, PR};
use crate::{Fields, Result, Row as Rec};
use postgres::{Client, Transaction};
use serde_json::{Value as J, json};

/// The prefix of the model names of a backup's pseudo-rows for module tables. No record can have
/// a model of this name.
pub const MODEL_PREFIX: &str = "sql.";

/// The table name of the pseudo-rows that carry a schema's sequences.
pub const SEQUENCE: &str = "$seq";

/// The session settings under which a row is turned into text and read back. A row's text depends
/// on them (a date, an interval, a number, a byte string), so the export and the restore set the
/// same ones. `lc_monetary` decides how a `money` value is written and read; `xmloption` decides
/// whether an `xml` value that is content and not a document is accepted (`CONTENT` takes both).
pub const TEXT_SETTINGS: &str = "SET LOCAL DateStyle = 'ISO, MDY'; SET LOCAL IntervalStyle = 'postgres'; \
     SET LOCAL TimeZone = 'UTC'; SET LOCAL extra_float_digits = 3; SET LOCAL bytea_output = 'hex'; \
     SET LOCAL lc_monetary = 'C'; SET LOCAL xmloption = content";

/// The model name of the pseudo-rows of one table.
pub fn pseudo_model(schema: &str, table: &str) -> String {
    format!("{MODEL_PREFIX}{schema}.{table}")
}

/// Whether `model` is the name of a pseudo-row of a module table: not a record.
pub fn is_pseudo(model: &str) -> bool {
    model.starts_with(MODEL_PREFIX)
}

/// `(schema, table)` of a pseudo-row's model name (`table` is [`SEQUENCE`] for sequences).
pub fn split_pseudo(model: &str) -> Option<(&str, &str)> {
    model.strip_prefix(MODEL_PREFIX)?.split_once('.')
}

/// What a module says about one of its tables (D99, decision 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TableClass {
    /// The rows are the only copy: a calculation that cannot be redone, an append-only history, a
    /// hand-entered layer. They are in every backup. This is what a table is unless the module
    /// says otherwise.
    Authoritative,
    /// A job of the module rebuilds the rows. A backup does not hold them; a restore makes the
    /// table empty and says so.
    Derived,
    /// The rows may be missing: a restore starts the table empty.
    Cache,
}

impl TableClass {
    pub fn as_str(self) -> &'static str {
        match self {
            TableClass::Authoritative => "authoritative",
            TableClass::Derived => "derived",
            TableClass::Cache => "cache",
        }
    }
}

/// What a backup reads of one module: its id and the tables it does not carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleExportSpec {
    pub module: String,
    /// Tables the module declared `Derived` or `Cache`, by bare name.
    pub skip: Vec<String>,
}

/// What an export of module rows needs: the module pool and, per module, what to leave out.
#[derive(Clone)]
pub struct ModuleExport {
    pub pool: ModuleSqlPool,
    pub modules: Vec<ModuleExportSpec>,
}

impl std::fmt::Debug for ModuleExport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleExport")
            .field("modules", &self.modules)
            .finish()
    }
}

/// The count and the digest of the rows of one table (see the module text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFacts {
    pub schema: String,
    pub table: String,
    pub rows: u64,
    pub md5: String,
}

/// What an export wrote besides the records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleExported {
    /// One entry for each table whose rows are in the backup, in the order written.
    pub tables: Vec<TableFacts>,
    /// `schema.table` of each table that is not in the backup because its module declared it
    /// `Derived` or `Cache`.
    pub left_out: Vec<String>,
    /// How many sequences were written.
    pub sequences: usize,
}

/// What the restore asks of the database for one module (see the module text).
#[derive(Debug, Clone)]
pub struct ModuleLoad {
    pub schema: String,
    /// What the backup says each table held. Every table in it is counted and digested after the
    /// load.
    pub expect: Vec<TableFacts>,
}

/// One piece of a module's rows for the restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// Rows of a table, each the text of a whole row.
    Rows { table: String, rows: Vec<String> },
    /// A sequence's position.
    Sequence {
        name: String,
        last: i64,
        called: bool,
    },
}

/// One table of a module's schema, as the catalogue lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleTable {
    pub name: String,
    /// `r` table, `p` partitioned table, `v` view, `m` materialized view, `S` sequence,
    /// `f` foreign table.
    pub kind: char,
    /// A partition of another table of the schema (its rows are read through the parent).
    pub partition: bool,
}

pub(crate) fn unsupported<T>() -> Result<T> {
    Err(
        "module tables in a backup need PostgreSQL (D44, D99); this database is not PostgreSQL"
            .into(),
    )
}

/// A name of a table or a sequence that a backup can carry. Any name PostgreSQL keeps is one (it
/// goes into a statement quoted, see [`ident`]), except one that holds `$seq`, which marks the
/// lines of a backup that carry sequences ([`SEQUENCE`]).
fn named(name: &str) -> Result<&str> {
    if !name.is_empty() && name.len() <= 63 && !name.contains(' ') && !name.contains(SEQUENCE) {
        Ok(name)
    } else {
        Err(format!(
            "the name {name:?} cannot be put into a backup: it is empty, longer than 63 bytes, or holds {SEQUENCE}"
        ))
    }
}

/// `name` as a quoted identifier.
fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `schema` has passed `check_schema`.
fn qname(schema: &str, table: &str) -> String {
    format!("\"{schema}\".{}", ident(table))
}

/// The statement that counts and digests one table's rows (see the module text). `ONLY`: an
/// inheritance child's rows are its own table's, and a partitioned table is read whole through its
/// parent. An empty table has the digest `md5('')`.
pub(crate) fn facts_sql(schema: &str, table: &str, kind: char) -> String {
    let only = if kind == 'p' { "" } else { "ONLY " };
    format!(
        "SELECT coalesce(sum(n), 0)::bigint, coalesce(md5(string_agg(b, '' ORDER BY k COLLATE \"C\")), md5('')) \
         FROM (SELECT left(h, 3) AS k, count(*) AS n, md5(string_agg(h, '' ORDER BY h COLLATE \"C\")) AS b \
               FROM (SELECT md5(w.*::text) AS h FROM {only}{} w) r GROUP BY 1) q",
        qname(schema, table)
    )
}

/// How the rows of one table are put in order for a backup (see the module text, "Order").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RowOrder {
    /// The columns of the primary key in key order, each quoted, with whether the column has a
    /// collation that is not `C` and so is ordered `COLLATE "C"`.
    Key(Vec<(String, bool)>),
    /// The bytes of the text of the row.
    Text,
}

/// The order a table's rows are written in: its primary key when it has one that can be ordered
/// without the locale of the database, else the bytes of the row text. A column is taken as it is
/// when its type has no collation (`attcollation = 0`) and is a base type or an enum, or when its
/// collation is `C` or `POSIX`; a column that has another collation is ordered `COLLATE "C"`; a
/// column of any other kind (a domain over a type without collation, a composite, a range) sends
/// the table to the order of its text.
pub(crate) fn row_order_of(
    c: &mut impl postgres::GenericClient,
    schema: &str,
    table: &str,
) -> PR<RowOrder> {
    // The key of a partitioned table is the one of its parent; an inheritance child has its own.
    // Only the key columns count: an INCLUDE column of the key's index is not part of the key and
    // may be of a type that has no ordering (json, xml, point).
    let rows = c.query(
        "SELECT quote_ident(a.attname::text), \
                CASE WHEN a.attcollation = 0 AND t.typtype IN ('b', 'e') THEN 'plain' \
                     WHEN a.attcollation IN (950, 951) AND t.typtype IN ('b', 'd') THEN 'plain' \
                     WHEN a.attcollation <> 0 AND t.typtype IN ('b', 'd') THEN 'collated' \
                     ELSE 'other' END \
         FROM pg_index i \
         CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord) \
         JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum \
         JOIN pg_type t ON t.oid = a.atttypid \
         WHERE i.indrelid = $1::text::regclass AND i.indisprimary \
           AND k.ord <= i.indnkeyatts \
         ORDER BY k.ord",
        &[&qname(schema, table)],
    )?;
    let mut key = Vec::with_capacity(rows.len());
    for r in &rows {
        let (col, class): (String, String) = (r.get(0), r.get(1));
        match class.as_str() {
            "plain" => key.push((col, false)),
            "collated" => key.push((col, true)),
            _ => return Ok(RowOrder::Text),
        }
    }
    Ok(if key.is_empty() {
        RowOrder::Text
    } else {
        RowOrder::Key(key)
    })
}

/// The statement that reads the text of every row of one table in the order of `order` (see the
/// module text). `ONLY` as in [`facts_sql`].
pub(crate) fn rows_sql(schema: &str, table: &str, kind: char, order: &RowOrder) -> String {
    let only = if kind == 'p' { "" } else { "ONLY " };
    let from = qname(schema, table);
    match order {
        RowOrder::Key(cols) => {
            let by: Vec<String> = cols
                .iter()
                .map(|(c, collated)| {
                    if *collated {
                        format!("w.{c} COLLATE \"C\"")
                    } else {
                        format!("w.{c}")
                    }
                })
                .collect();
            format!(
                "SELECT w.*::text FROM {only}{from} w ORDER BY {}",
                by.join(", ")
            )
        }
        RowOrder::Text => format!(
            "SELECT t FROM (SELECT w.*::text AS t FROM {only}{from} w) s ORDER BY t COLLATE \"C\""
        ),
    }
}

fn tables_of(c: &mut impl postgres::GenericClient, schema: &str) -> PR<Vec<ModuleTable>> {
    let rows = c.query(
        "SELECT c.relname::text, c.relkind::text, c.relispartition \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relkind IN ('r','p','v','m','S','f') \
           AND NOT (c.relkind = 'v' AND c.relname LIKE '\\_own\\_%' \
                    AND coalesce(obj_description(c.oid, 'pg_class'), '') LIKE 'obop: read view of the model %') \
         ORDER BY c.relname",
        &[&schema],
    )?;
    Ok(rows
        .iter()
        .map(|r| ModuleTable {
            name: r.get(0),
            kind: r.get::<_, String>(1).chars().next().unwrap_or('r'),
            partition: r.get(2),
        })
        .collect())
}

/// The module tables of every `mod_*` schema that hold the tables of a database: what the export
/// of a backup that was given no module pool refuses on.
pub(crate) fn schemas_with_tables(tx: &mut Transaction<'_>) -> PR<Vec<String>> {
    let rows = tx.query(
        "SELECT DISTINCT n.nspname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname LIKE 'mod\\_%' AND c.relkind IN ('r','p') ORDER BY 1",
        &[],
    )?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

/// Write the rows of the modules into `sink`, from `snapshot` (a name that `pg_export_snapshot()`
/// gave, on the open transaction `main`). Returns what was written.
pub(crate) fn export(
    main: &mut Transaction<'_>,
    snapshot: &str,
    spec: &ModuleExport,
    batch: usize,
    sink: &mut crate::RowSink<'_>,
) -> PR<ModuleExported> {
    let mut out = ModuleExported::default();
    let limit = batch.max(1) as i32;
    // Every `mod_*` schema that holds tables must be one a module of the build owns: the rows of
    // any other would be missing from a backup that looks complete.
    let owned: Vec<String> = spec
        .modules
        .iter()
        .filter_map(|m| spec.pool.handle(&m.module).map(|h| h.schema().to_string()))
        .collect();
    let unowned: Vec<String> = schemas_with_tables(main)?
        .into_iter()
        .filter(|s| !owned.contains(s))
        .collect();
    if !unowned.is_empty() {
        return Err(format!(
            "module_rows_not_backed_up: the database holds tables in module schemas that no module of this build owns ({}); a backup without their rows would look complete. Back up with the build that has those modules, or drop the schemas once their rows are no longer needed (D99)",
            unowned.join(", ")
        )
        .into());
    }
    for m in &spec.modules {
        let handle = spec.pool.handle(&m.module).ok_or_else(|| {
            format!(
                "module {}: it is not one of the modules the module pool was opened for",
                m.module
            )
        })?;
        let schema = handle.schema().to_string();
        check_schema(&schema)?;
        let part = handle.snapshot_read(snapshot, |tx| {
            tx.batch_execute(TEXT_SETTINGS)?;
            let tables = tables_of(tx, &schema)?;
            let mut part = ModuleExported::default();
            for t in &tables {
                if t.partition || !matches!(t.kind, 'r' | 'p') {
                    continue;
                }
                if m.skip.contains(&t.name) {
                    part.left_out.push(format!("{schema}.{}", t.name));
                    continue;
                }
                named(&t.name)?;
                let r = tx.query_one(&facts_sql(&schema, &t.name, t.kind), &[])?;
                let facts = TableFacts {
                    schema: schema.clone(),
                    table: t.name.clone(),
                    rows: r.get::<_, i64>(0) as u64,
                    md5: r.get(1),
                };
                // The count of a large table takes a while, and the main transaction was idle.
                main.batch_execute("SELECT 1")?;
                let order = row_order_of(tx, &schema, &t.name)?;
                let stmt = tx.prepare(&rows_sql(&schema, &t.name, t.kind, &order))?;
                let portal = tx.bind(&stmt, &[])?;
                let model = pseudo_model(&schema, &t.name);
                let mut n = 0u64;
                loop {
                    let rows = tx.query_portal(&portal, limit)?;
                    if rows.is_empty() {
                        break;
                    }
                    let mut lines: Vec<Rec> = Vec::with_capacity(rows.len());
                    for r in &rows {
                        n += 1;
                        let mut f = Fields::new();
                        f.insert("row".into(), J::String(r.get::<_, String>(0)));
                        lines.push((model.clone(), n.to_string(), f));
                    }
                    sink(&lines).map_err(PErr::Msg)?;
                    // The main transaction is idle while this one reads: a query now and then
                    // keeps its idle limit from ending the snapshot.
                    main.batch_execute("SELECT 1")?;
                }
                if n != facts.rows {
                    return Err(format!(
                        "{schema}.{}: the snapshot gave {} rows to count and {n} to read",
                        t.name, facts.rows
                    )
                    .into());
                }
                part.tables.push(facts);
            }
            // A sequence's position is not part of a snapshot: it is read now, at or after the
            // rows, so it is never behind a value a row holds.
            for t in tables.iter().filter(|t| t.kind == 'S') {
                named(&t.name)?;
                let r = tx.query_one(
                    &format!(
                        "SELECT last_value, is_called FROM {}",
                        qname(&schema, &t.name)
                    ),
                    &[],
                )?;
                let mut f = Fields::new();
                f.insert("last".into(), json!(r.get::<_, i64>(0)));
                f.insert("called".into(), json!(r.get::<_, bool>(1)));
                sink(&[(pseudo_model(&schema, SEQUENCE), t.name.clone(), f)]).map_err(PErr::Msg)?;
                part.sequences += 1;
            }
            Ok(part)
        })?;
        out.tables.extend(part.tables);
        out.left_out.extend(part.left_out);
        out.sequences += part.sequences;
    }
    Ok(out)
}

pub(crate) fn tables(c: &mut Client, schema: &str) -> PR<Vec<ModuleTable>> {
    check_schema(schema)?;
    tables_of(c, schema)
}

/// Drop what a module's schema holds (its tables, views, sequences, functions and types), keeping
/// the schema, its owner and its grants. In one transaction.
///
/// A view of another module that reads this schema (a declared import, D99 Decision 17) would be
/// dropped by the CASCADE below, and nothing would make it again. The wipe is refused then, unless
/// that view is in a schema of `readers`: the caller wipes those schemas too and replays them.
pub(crate) fn wipe(c: &mut Client, schema: &str, readers: &[String]) -> PR<()> {
    check_schema(schema)?;
    let mut tx = c.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout = 5000; SET LOCAL search_path = pg_catalog, pg_temp")?;
    let ns = schema.to_string();
    let outside: Vec<String> = crate::modlink::dependents_outside(&mut tx, schema)
        .map_err(PErr::Msg)?
        .into_iter()
        .map(|(_, n)| n)
        .filter(|n| {
            !readers
                .iter()
                .any(|r| n.split_once('.').is_some_and(|(s, _)| s == r))
        })
        .collect();
    if !outside.is_empty() {
        return Err(PErr::Msg(format!(
            "{schema} is read by {}, which are not part of this wipe: wiping it would drop them and nothing would make them again. Restore the module that owns them with it, or drop them first",
            outside.join(", ")
        )));
    }
    // Views first (they depend on tables), then tables, sequences, routines and types. CASCADE
    // covers what depends on them inside the schema. A view of another module that reads the schema
    // was refused above, unless its module is wiped and replayed too.
    let kinds = [
        ("v", "VIEW"),
        ("m", "MATERIALIZED VIEW"),
        ("f", "FOREIGN TABLE"),
        ("r", "TABLE"),
        ("p", "TABLE"),
        ("S", "SEQUENCE"),
    ];
    for (k, word) in kinds {
        let names: Vec<String> = tx
            .query(
                "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind::text = $2 AND NOT c.relispartition ORDER BY c.oid DESC",
                &[&ns, &k],
            )?
            .iter()
            .map(|r| r.get(0))
            .collect();
        for n in names {
            tx.batch_execute(&format!("DROP {word} IF EXISTS {n} CASCADE"))?;
        }
    }
    let routines: Vec<(String, String)> = tx
        .query(
            "SELECT p.oid::regprocedure::text, CASE p.prokind WHEN 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = $1 AND p.prokind IN ('f','p') ORDER BY p.oid DESC",
            &[&ns],
        )?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    for (r, word) in routines {
        tx.batch_execute(&format!("DROP {word} IF EXISTS {r} CASCADE"))?;
    }
    let types: Vec<String> = tx
        .query(
            "SELECT format('%I.%I', n.nspname, t.typname) FROM pg_type t \
             JOIN pg_namespace n ON n.oid = t.typnamespace \
             WHERE n.nspname = $1 AND t.typtype IN ('e','d','r','m','c') AND t.typelem = 0 \
               AND (t.typtype <> 'c' OR NOT EXISTS (SELECT 1 FROM pg_class c WHERE c.oid = t.typrelid AND c.relkind <> 'c')) \
             ORDER BY t.oid DESC",
            &[&ns],
        )?
        .iter()
        .map(|r| r.get(0))
        .collect();
    for t in types {
        tx.batch_execute(&format!("DROP TYPE IF EXISTS {t} CASCADE"))?;
    }
    tx.commit()?;
    Ok(())
}

/// The statement that reads one chunk of rows of `table` into itself: the column list excludes
/// generated columns, and an identity column is given its value.
fn insert_sql(tx: &mut Transaction<'_>, schema: &str, table: &str) -> PR<String> {
    let cols: Vec<String> = tx
        .query_one(
            "SELECT array_agg(quote_ident(a.attname) ORDER BY a.attnum)              FROM pg_attribute a WHERE a.attrelid = ($1::text || '.' || $2::text)::regclass                AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = ''",
            &[&format!("\"{schema}\""), &ident(table)],
        )?
        .try_get::<_, Option<Vec<String>>>(0)?
        .ok_or_else(|| PErr::Msg(format!("{schema}.{table} has no columns to load")))?;
    let list = cols.join(", ");
    let picks = cols
        .iter()
        .map(|c| format!("(v).{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let q = qname(schema, table);
    Ok(format!(
        "INSERT INTO {q} ({list}) OVERRIDING SYSTEM VALUE          SELECT {picks} FROM (SELECT u.x::{q} AS v FROM unnest($1::text[]) AS u(x) OFFSET 0) q"
    ))
}

/// Load the rows of one module's schema in ONE transaction (see the module text). Returns what the
/// tables hold afterwards.
pub(crate) fn load(
    c: &mut Client,
    job: &ModuleLoad,
    next: &mut dyn FnMut() -> Result<Option<Chunk>>,
) -> PR<Vec<TableFacts>> {
    let schema = job.schema.as_str();
    check_schema(schema)?;
    let mut tx = c.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout = 10000; SET LOCAL statement_timeout = 0")?;
    tx.batch_execute(TEXT_SETTINGS)?;
    let tables = tables_of(&mut tx, schema)?;
    let data: Vec<&ModuleTable> = tables
        .iter()
        .filter(|t| matches!(t.kind, 'r' | 'p') && !t.partition)
        .collect();
    // Foreign keys: every one is deferred for this transaction. One that is not deferrable is
    // made so, and made what it was before once the constraints have been checked.
    tx.batch_execute("SET LOCAL search_path = pg_catalog, pg_temp")?;
    let fks: Vec<(String, String)> = tx
        .query(
            "SELECT format('ALTER TABLE %s ALTER CONSTRAINT %I DEFERRABLE INITIALLY DEFERRED', c.conrelid::regclass, c.conname), \
                    format('ALTER TABLE %s ALTER CONSTRAINT %I NOT DEFERRABLE', c.conrelid::regclass, c.conname) \
             FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace \
             WHERE n.nspname = $1 AND c.contype = 'f' AND NOT c.condeferrable AND c.conparentid = 0 \
             ORDER BY c.oid",
            &[&schema],
        )?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    for (defer, _) in &fks {
        tx.batch_execute(defer)?;
    }
    tx.batch_execute("SET CONSTRAINTS ALL DEFERRED")?;
    // The module's own triggers are off while its rows go in (they would write what the rows
    // already say), and each goes back to the state it had.
    let triggers: Vec<(String, String, String)> = tx
        .query(
            "SELECT c.oid::regclass::text, format('%I', t.tgname), t.tgenabled::text \
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND NOT t.tgisinternal AND t.tgparentid = 0 ORDER BY t.oid",
            &[&schema],
        )?
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    for (rel, trg, _) in &triggers {
        tx.batch_execute(&format!("ALTER TABLE {rel} DISABLE TRIGGER {trg}"))?;
    }
    tx.batch_execute(&format!("SET LOCAL search_path = \"{schema}\", pg_temp"))?;
    let mut inserts: std::collections::BTreeMap<String, String> = Default::default();
    let mut loaded = std::collections::BTreeSet::new();
    while let Some(chunk) = next().map_err(PErr::Msg)? {
        match chunk {
            Chunk::Rows { table, rows } => {
                named(&table)?;
                if !data.iter().any(|t| t.name == table) {
                    return Err(PErr::Msg(format!(
                        "the backup has rows for {schema}.{table}, and the schema this build makes has no such table"
                    )));
                }
                if !inserts.contains_key(&table) {
                    let sql = insert_sql(&mut tx, schema, &table)?;
                    inserts.insert(table.clone(), sql);
                }
                loaded.insert(table.clone());
                tx.execute(&inserts[&table], &[&rows])?;
            }
            Chunk::Sequence { name, last, called } => {
                named(&name)?;
                if !tables.iter().any(|t| t.kind == 'S' && t.name == name) {
                    return Err(PErr::Msg(format!(
                        "the backup has the sequence {schema}.{name}, and the schema this build makes has none"
                    )));
                }
                tx.execute(
                    "SELECT setval($1::text::regclass, $2, $3)",
                    &[&qname(schema, &name), &last, &called],
                )?;
            }
        }
    }
    // The tables that were not asked about in the backup (their module said Derived or Cache) stay
    // empty; their materialized views are refreshed from what is there.
    tx.batch_execute("SET LOCAL search_path = pg_catalog, pg_temp")?;
    let mviews: Vec<String> = tx
        .query(
            "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind = 'm' AND c.relispopulated ORDER BY c.oid",
            &[&schema],
        )?
        .iter()
        .map(|r| r.get(0))
        .collect();
    tx.batch_execute("SET CONSTRAINTS ALL IMMEDIATE")?;
    for (_, undefer) in fks.iter().rev() {
        tx.batch_execute(undefer)?;
    }
    for (rel, trg, state) in &triggers {
        let how = match state.as_str() {
            "O" => "ENABLE",
            "A" => "ENABLE ALWAYS",
            "R" => "ENABLE REPLICA",
            _ => continue,
        };
        tx.batch_execute(&format!("ALTER TABLE {rel} {how} TRIGGER {trg}"))?;
    }
    for mv in &mviews {
        tx.batch_execute(&format!("REFRESH MATERIALIZED VIEW {mv}"))?;
    }
    // What the tables hold now, against what the backup says they held.
    let mut got = Vec::new();
    for want in &job.expect {
        named(&want.table)?;
        let kind = data
            .iter()
            .find(|t| t.name == want.table)
            .map(|t| t.kind)
            .ok_or_else(|| {
                PErr::Msg(format!(
                    "the backup holds {}.{}, and the schema this build makes has no such table",
                    want.schema, want.table
                ))
            })?;
        let r = tx.query_one(&facts_sql(schema, &want.table, kind), &[])?;
        let facts = TableFacts {
            schema: schema.to_string(),
            table: want.table.clone(),
            rows: r.get::<_, i64>(0) as u64,
            md5: r.get(1),
        };
        if facts != *want {
            return Err(PErr::Msg(format!(
                "{schema}.{}: after the load the table holds {} rows with digest {}, and the backup says {} rows with digest {}",
                want.table, facts.rows, facts.md5, want.rows, want.md5
            )));
        }
        got.push(facts);
    }
    tx.commit()?;
    Ok(got)
}
