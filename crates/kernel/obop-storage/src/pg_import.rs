//! The records of a restore on PostgreSQL: many records per statement.
//!
//! `Backend::import` used to write each record with a statement of its own. A statement sent as
//! text is prepared and then executed, so a record cost two round trips, and a database a few
//! milliseconds away took about 7 ms a record (1.67 million records: hours). Here consecutive
//! records for the same target (the document table, or one shape of a typed table) are queued
//! and written by one statement that takes the values from arrays, in array order, so the
//! sequences draw exactly as a loop of single inserts would draw them.
//!
//! * Documents: `INSERT ... SELECT ... FROM unnest($1::text[], $2::text[], $3::jsonb[]) WITH
//!   ORDINALITY ... ORDER BY ord`.
//! * Typed tables: `INSERT ... SELECT ... FROM jsonb_array_elements($1) WITH ORDINALITY ...
//!   jsonb_to_record ... ORDER BY ord`, one statement per run of records that write the same
//!   columns. Every column without an identity or a computed value is named, given or not: a
//!   backup leaves out exactly the NULL columns of a row, so an absent field is NULL, also where
//!   the column has a default (`pg_typed::shape`). Records that differ only in which nullable
//!   columns are NULL are therefore one statement; a `NOT NULL` column with a default is named
//!   only when the record gives it, so records that differ there are different statements. The
//!   values that the database computes are read back in one statement per run.
//!
//! Every value is a bound parameter; the statement text holds only validated identifiers. A run
//! is written when it holds [`ImportBatch::rows`] records or about [`ImportBatch::bytes`] bytes of
//! record text, when the next record is for another target, and at the end, so memory stays
//! bounded whatever the size of the records. The whole restore is still one transaction.
//!
//! The order of the sequences inside a statement rests on `INSERT ... SELECT ... ORDER BY` drawing
//! the default values after the sort. PostgreSQL does not promise that; it holds for the planners
//! tested, and the differential tests (a restore with one record per statement is the oracle) are
//! what would notice a change.
//!
//! When a statement fails on the data (SQLSTATE class 22 or 23), the run is tried again record by
//! record inside a savepoint, so that the error names the first record the database refuses.
//!
//! `OBOP_RESTORE_BATCH_ROWS=1` gives back the old statement per record (the way back, and the
//! oracle of the differential tests).

use crate::pg_hist;
use crate::pgpool::{PErr, PR};
use crate::typed::{Registry, TypedSpec};
use crate::{Fields, J, Result, Row};
use postgres::Client;
use std::sync::Arc;

/// The environment variable that sets the records per statement of a restore.
pub const ENV_ROWS: &str = "OBOP_RESTORE_BATCH_ROWS";
/// The environment variable that sets the bytes of record text per statement of a restore.
pub const ENV_BYTES: &str = "OBOP_RESTORE_BATCH_BYTES";

const DEFAULT_ROWS: usize = 500;
const DEFAULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
/// Well under what PostgreSQL allows for one `jsonb` value (a little under 256 MiB), which is what
/// a run of a typed table is sent as.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// How much one statement of a restore carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportBatch {
    /// Records per statement; 1 writes each record with a statement of its own (the old path).
    pub rows: usize,
    /// About this many bytes of record text per statement (a run is written when it passes it; a
    /// single record larger than this goes alone).
    pub bytes: usize,
}

impl Default for ImportBatch {
    fn default() -> Self {
        ImportBatch {
            rows: DEFAULT_ROWS,
            bytes: DEFAULT_BYTES,
        }
    }
}

impl ImportBatch {
    /// The settings of the environment (the defaults where a variable is not set); a value that
    /// is not a whole number in range is refused, before anything is written.
    pub fn from_env() -> Result<Self> {
        Self::from_values(
            std::env::var(ENV_ROWS).ok().as_deref(),
            std::env::var(ENV_BYTES).ok().as_deref(),
        )
    }

    pub(crate) fn from_values(rows: Option<&str>, bytes: Option<&str>) -> Result<Self> {
        let get = |name: &str, v: Option<&str>, default: usize, max: usize| -> Result<usize> {
            let Some(v) = v else {
                return Ok(default);
            };
            v.trim()
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=max).contains(n))
                .ok_or_else(|| format!("{name} must be a whole number from 1 to {max}"))
        };
        Ok(ImportBatch {
            rows: get(ENV_ROWS, rows, DEFAULT_ROWS, MAX_ROWS)?,
            bytes: get(ENV_BYTES, bytes, DEFAULT_BYTES, MAX_BYTES)?,
        })
    }
}

/// A cheap size of a record's text: what the statement will carry, to within a small factor.
fn weight(v: &J) -> usize {
    match v {
        J::String(s) => s.len() + 4,
        J::Array(a) => a.iter().map(weight).sum::<usize>() + 2,
        J::Object(m) => weight_of(m),
        _ => 8,
    }
}

fn weight_of(m: &Fields) -> usize {
    m.iter()
        .map(|(k, v)| k.len() + 4 + weight(v))
        .sum::<usize>()
        + 2
}

/// The records queued for one statement.
enum Run {
    Docs {
        models: Vec<String>,
        ids: Vec<String>,
        data: Vec<J>,
        bytes: usize,
    },
    Typed {
        spec: Arc<TypedSpec>,
        cols: Vec<String>,
        overriding: bool,
        ids: Vec<String>,
        objs: Vec<J>,
        /// The values the database computes, as the backup holds them, per queued record.
        generated: Vec<Fields>,
        bytes: usize,
    },
}

impl Run {
    fn len(&self) -> usize {
        match self {
            Run::Docs { ids, .. } | Run::Typed { ids, .. } => ids.len(),
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Run::Docs { bytes, .. } | Run::Typed { bytes, .. } => *bytes,
        }
    }

    /// Write the queued records and say how many there were.
    fn write(mut self, c: &mut Client) -> PR<usize> {
        note_write(self.len(), self.bytes());
        let n = self.len();
        if n == 1 {
            // A single record: an error is already about that record.
            self.insert_range(c, 0, 1).map_err(|e| self.named(0, e))?;
        } else {
            // In a savepoint, so that a refusal of the data can be traced to its record.
            c.batch_execute("SAVEPOINT obop_restore_run")?;
            match self.insert_range(c, 0, n) {
                Ok(()) => c.batch_execute("RELEASE SAVEPOINT obop_restore_run")?,
                Err(e) if is_data_error(&e) => {
                    c.batch_execute("ROLLBACK TO SAVEPOINT obop_restore_run")?;
                    return Err(self.find_failure(c, e));
                }
                Err(e) => return Err(e),
            }
        }
        self.check_generated(c)?;
        Ok(n)
    }

    /// Write the records `from..to` with one statement.
    fn insert_range(&mut self, c: &mut Client, from: usize, to: usize) -> PR<()> {
        match self {
            Run::Docs {
                models, ids, data, ..
            } => {
                c.execute(
                    "INSERT INTO obop_record (model, id, data)
                     SELECT t.model, t.id, t.data
                       FROM unnest($1::text[], $2::text[], $3::jsonb[])
                            WITH ORDINALITY AS t(model, id, data, ord)
                      ORDER BY t.ord",
                    &[&&models[from..to], &&ids[from..to], &&data[from..to]],
                )?;
                Ok(())
            }
            Run::Typed {
                spec,
                cols,
                overriding,
                objs,
                ..
            } => {
                // The whole run is moved into the array and back, not copied.
                let whole = from == 0 && to == objs.len();
                let arr = J::Array(if whole {
                    std::mem::take(objs)
                } else {
                    objs[from..to].to_vec()
                });
                let done = crate::pg_typed::insert_many(c, spec, cols, *overriding, &arr);
                if whole && let J::Array(v) = arr {
                    *objs = v;
                }
                done
            }
        }
    }

    /// The error of record `i`, with its model and id in front.
    fn named(&self, i: usize, e: PErr) -> PErr {
        let (model, id) = match self {
            Run::Docs { models, ids, .. } => (models[i].as_str(), ids[i].as_str()),
            Run::Typed { spec, ids, .. } => (spec.model.as_str(), ids[i].as_str()),
        };
        match e {
            PErr::Pg(d) => PErr::Msg(format!("{model} {id}: {}", crate::pgpool::describe(&d))),
            other => other,
        }
    }

    /// A statement of this run was refused for its data (the run is rolled back to its
    /// savepoint): write the records one at a time and return the error of the first that the
    /// database refuses, with its model and id; the first error if none is.
    fn find_failure(&mut self, c: &mut Client, first: PErr) -> PErr {
        for i in 0..self.len() {
            if let Err(e) = self.insert_range(c, i, i + 1) {
                return self.named(i, e);
            }
        }
        first
    }

    /// A generated value that the database computes differently refuses the restore (D104
    /// Decision 12).
    fn check_generated(&self, c: &mut Client) -> PR<()> {
        let Run::Typed {
            spec,
            ids,
            generated,
            ..
        } = self
        else {
            return Ok(());
        };
        let check: Vec<usize> = (0..ids.len())
            .filter(|i| !generated[*i].is_empty())
            .collect();
        if check.is_empty() {
            return Ok(());
        }
        let wanted: Vec<String> = check.iter().map(|i| ids[*i].clone()).collect();
        let back = crate::pg_typed::get_many(c, spec, &wanted)?;
        for (at, i) in check.iter().enumerate() {
            for (k, v) in &generated[*i] {
                if back[at].as_ref().and_then(|b| b.get(k)) != Some(v) {
                    return Err(format!(
                        "{} {}: {k} is computed by the database and the backup holds another value",
                        spec.model, ids[*i]
                    )
                    .into());
                }
            }
        }
        Ok(())
    }
}

/// The database refused the data of a statement (a value out of range or of the wrong form, a
/// duplicate key, a failed check: SQLSTATE class 22 or 23), not the connection or a time limit.
fn is_data_error(e: &PErr) -> bool {
    match e {
        PErr::Pg(d) => d
            .code()
            .is_some_and(|c| matches!(c.code().get(..2), Some("22" | "23"))),
        _ => false,
    }
}

/// What the tests look at: the size of each statement a restore writes.
#[cfg(test)]
fn note_write(records: usize, bytes: usize) {
    tests::WRITES.with(|w| w.borrow_mut().push((records, bytes)));
}

#[cfg(not(test))]
fn note_write(_records: usize, _bytes: usize) {}

/// Write the records of `next` into the open transaction: the entries of the change history are
/// queued with `history` (and written when each batch of the stream has been read); every other
/// record goes to its table. Returns the number of records written, entries included.
pub(crate) fn load(
    c: &mut Client,
    typed: &Registry,
    history: &mut pg_hist::Import,
    batch: ImportBatch,
    next: &mut dyn FnMut() -> Result<Option<Vec<Row>>>,
) -> PR<usize> {
    let mut n = 0;
    let mut run: Option<Run> = None;
    while let Some(rows) = next()? {
        for (model, id, fields) in rows {
            if history.take(&model, &id, &fields)? {
                n += 1;
                continue;
            }
            if batch.rows <= 1 {
                n += one(c, typed, model, id, fields)?;
                continue;
            }
            // Take the record apart; queue it where it belongs, and write what was queued first
            // when it is for another target (the order of the stream is the order of the
            // sequences) or would pass the limits.
            match typed.get(&model) {
                Some(spec) => {
                    let (writable, generated) = spec.restore(&id, &fields)?;
                    let s = crate::pg_typed::shape(&spec, &id, &writable, true, true)?;
                    let size = weight_of(&s.obj) + s.id.len();
                    let same = matches!(&run, Some(Run::Typed { spec: t, cols, overriding, .. })
                        if t.model == spec.model && *cols == s.cols && *overriding == s.overriding);
                    flush_if(c, &mut run, !same, size, batch, &mut n)?;
                    let r = run.get_or_insert_with(|| Run::Typed {
                        spec: spec.clone(),
                        cols: s.cols.clone(),
                        overriding: s.overriding,
                        ids: Vec::new(),
                        objs: Vec::new(),
                        generated: Vec::new(),
                        bytes: 0,
                    });
                    let Run::Typed {
                        ids,
                        objs,
                        generated: gen_,
                        bytes,
                        ..
                    } = r
                    else {
                        unreachable!("a typed run was just made or kept")
                    };
                    ids.push(s.id);
                    objs.push(J::Object(s.obj));
                    gen_.push(generated);
                    *bytes += size;
                }
                None => {
                    let size = weight_of(&fields) + model.len() + id.len();
                    let data = J::Object(fields);
                    let same = matches!(&run, Some(Run::Docs { .. }));
                    flush_if(c, &mut run, !same, size, batch, &mut n)?;
                    let r = run.get_or_insert_with(|| Run::Docs {
                        models: Vec::new(),
                        ids: Vec::new(),
                        data: Vec::new(),
                        bytes: 0,
                    });
                    let Run::Docs {
                        models,
                        ids,
                        data: rows,
                        bytes,
                    } = r
                    else {
                        unreachable!("a document run was just made or kept")
                    };
                    models.push(model);
                    ids.push(id);
                    rows.push(data);
                    *bytes += size;
                }
            }
            if run
                .as_ref()
                .is_some_and(|r| r.len() >= batch.rows || r.bytes() >= batch.bytes)
            {
                n += run.take().map_or(Ok(0), |r| r.write(c))?;
            }
        }
        history.flush(c)?;
    }
    if let Some(r) = run.take() {
        n += r.write(c)?;
    }
    Ok(n)
}

/// Write the queued run first if the next record is for another target, or would take it past
/// the limits.
fn flush_if(
    c: &mut Client,
    run: &mut Option<Run>,
    other_target: bool,
    size: usize,
    batch: ImportBatch,
    n: &mut usize,
) -> PR<()> {
    let over = run
        .as_ref()
        .is_some_and(|r| r.len() >= batch.rows || r.bytes() + size > batch.bytes);
    if (other_target || over)
        && let Some(r) = run.take()
    {
        *n += r.write(c)?;
    }
    Ok(())
}

/// One record with a statement of its own: the path before batching, kept as the way back
/// (`OBOP_RESTORE_BATCH_ROWS=1`) and as the oracle of the tests.
fn one(c: &mut Client, typed: &Registry, model: String, id: String, fields: Fields) -> PR<usize> {
    if let Some(spec) = typed.get(&model) {
        // A typed model's records go to its own table, each value through the check of its
        // column; a generated value that the database computes differently refuses the restore
        // (D104 Decision 12).
        let (writable, generated) = spec.restore(&id, &fields)?;
        crate::pg_typed::insert(c, &spec, &id, &writable, true)?;
        if !generated.is_empty() {
            let back = crate::pg_typed::get(c, &spec, &id, false)?;
            for (k, v) in &generated {
                if back.as_ref().and_then(|b| b.get(k)) != Some(v) {
                    return Err(format!(
                        "{model} {id}: {k} is computed by the database and the backup holds another value"
                    )
                    .into());
                }
            }
        }
        return Ok(1);
    }
    let data = J::Object(fields);
    c.execute(
        "INSERT INTO obop_record (model, id, data) VALUES ($1, $2, $3)",
        &[&model, &id, &data],
    )?;
    Ok(1)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// The statements this thread wrote for restores, as (records, bytes): what the limits
        /// tests look at.
        pub(crate) static WRITES: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    }

    #[test]
    fn the_settings_default_and_refuse_what_is_not_a_number_in_range() {
        assert_eq!(
            ImportBatch::from_values(None, None).unwrap(),
            ImportBatch::default()
        );
        let b = ImportBatch::from_values(Some(" 1 "), Some("1048576")).unwrap();
        assert_eq!((b.rows, b.bytes), (1, 1_048_576));
        for bad in ["0", "-1", "x", "", "1.5", "100001"] {
            let e = ImportBatch::from_values(Some(bad), None).unwrap_err();
            assert!(e.starts_with(ENV_ROWS), "{bad}: {e}");
        }
        assert!(
            ImportBatch::from_values(None, Some("0"))
                .unwrap_err()
                .starts_with(ENV_BYTES)
        );
        assert!(ImportBatch::from_values(None, Some("67108865")).is_err());
        assert!(ImportBatch::from_values(None, Some("67108864")).is_ok());
    }

    #[test]
    fn the_weight_of_a_record_follows_its_text() {
        let small = serde_json::json!({"a": "x"});
        let big = serde_json::json!({"a": "x".repeat(10_000), "b": ["y".repeat(5_000)]});
        assert!(weight(&small) < 40);
        assert!(weight(&big) >= 15_000);
    }
}
