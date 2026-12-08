//! The typed layout on PostgreSQL (D104): the table of a model, its statements, and
//! [`TypedLayout`], the second implementation of the `Layout` trait of the query emitter.
//!
//! Every name that reaches a statement is a validated identifier in double quotes (the names of
//! the spec were checked by `TypedSpec::new`); every value is a bound parameter; the DDL is
//! printed from the spec, never from text an author wrote. The record is handed to the database
//! as one `jsonb` parameter and taken apart by `jsonb_to_record` into the column types, so a value
//! lands as the column's own input function reads it (a decimal keeps its scale, a uuid is
//! printed as PostgreSQL prints it).
//!
//! A record's document is built in the statement with conversions that do not depend on the
//! session (no `to_jsonb` of a `timestamptz`, which would write the offset of the session's
//! `TimeZone`).

use crate::keyexpr::{self, Slot};
use crate::pg_sql::{Layout, Layouts};
use crate::pgpool::PR;
use crate::spec::{Col, Ident};
use crate::typed::{DefaultForm, IdDefault, IdType, Identity, PgType, TypedField, TypedSpec};
use crate::{Fields, J, Result};
use postgres::Client;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) fn q(name: &str) -> String {
    // The names were validated as `[a-z0-9_]{1,64}` when the spec was made.
    debug_assert!(crate::ident(name).is_ok(), "{name}");
    format!("\"{name}\"")
}

pub(crate) fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The columns of the table of a model, key first.
pub(crate) fn id_sql_type(spec: &TypedSpec) -> String {
    spec.id_type.pg().sql()
}

// ---- the document of a row ---------------------------------------------------------------------

/// The JSON value the document holds for the column `c` of type `ty` (never `NULL`: the caller
/// leaves out the key of a NULL column).
pub(crate) fn to_doc_value(ty: &PgType, c: &str) -> String {
    match ty {
        PgType::Text
        | PgType::Boolean
        | PgType::Jsonb
        | PgType::SmallInt
        | PgType::Integer
        | PgType::BigInt => c.to_string(),
        PgType::Uuid | PgType::Numeric | PgType::NumericPs { .. } | PgType::Enum(_) => {
            format!("{c}::text")
        }
        PgType::Date => date_text_sql(c),
        PgType::Timestamptz => instant_text_sql(c),
        PgType::TextArray => format!("to_jsonb({c})"),
    }
}

/// The text of a `date` column as PostgreSQL's own under `DateStyle` ISO, for any date it holds
/// (D104 Decision 4, amended 2026-12-02, OR-47): the year, month and day come from `extract` (a
/// `to_char` of a date converts it to a timestamp, which fails past 294276 AD, and leaves the era
/// off a BC date), the year is padded to four digits only when it is shorter (`lpad` cuts a
/// longer one), ` BC` follows a year before 1 AD, and `infinity` and `-infinity` are written as
/// such. For the years 0001 to 9999 it is what `to_char(c, 'YYYY-MM-DD')` gives.
fn date_text_sql(c: &str) -> String {
    let year = format!("abs(extract(year FROM {c}))::bigint::text");
    format!(
        "(CASE WHEN {c} = 'infinity'::date THEN 'infinity' WHEN {c} = '-infinity'::date THEN '-infinity' ELSE          lpad({year}, greatest(4, char_length({year})), '0') || '-' ||          lpad(extract(month FROM {c})::int::text, 2, '0') || '-' ||          lpad(extract(day FROM {c})::int::text, 2, '0') ||          (CASE WHEN extract(year FROM {c}) < 0 THEN ' BC' ELSE '' END) END)"
    )
}

/// The text of a `timestamptz` column: its time in UTC in the canonical form of D72, with the year
/// and era rules of [`date_text_sql`] and the special values written as such.
fn instant_text_sql(c: &str) -> String {
    let u = format!("({c} AT TIME ZONE 'UTC')");
    let year = format!("abs(extract(year FROM {u}))::bigint::text");
    format!(
        "(CASE WHEN {c} = 'infinity'::timestamptz THEN 'infinity' WHEN {c} = '-infinity'::timestamptz THEN '-infinity' ELSE          lpad({year}, greatest(4, char_length({year})), '0') || '-' ||          lpad(extract(month FROM {u})::int::text, 2, '0') || '-' ||          lpad(extract(day FROM {u})::int::text, 2, '0') || 'T' ||          to_char({u}::time, 'HH24:MI:SS.US') || 'Z' ||          (CASE WHEN extract(year FROM {u}) < 0 THEN ' BC' ELSE '' END) END)"
    )
}

/// The document of the row of the table aliased `a`, as a `jsonb` expression: the fields whose
/// column is not NULL, joined with `||` (a function call takes at most 100 arguments).
pub(crate) fn doc_expr(spec: &TypedSpec, a: &str) -> String {
    if spec.fields.is_empty() {
        return "'{}'::jsonb".into();
    }
    let parts: Vec<String> = spec
        .fields
        .iter()
        .map(|f| {
            let c = format!("{a}.{}", q(&f.name));
            format!(
                "(CASE WHEN {c} IS NULL THEN '{{}}'::jsonb ELSE jsonb_build_object({}::text, {}) END)",
                lit(&f.name),
                to_doc_value(&f.ty, &c)
            )
        })
        .collect();
    format!("({})", parts.join(" || "))
}

/// The value the column `c` gets from the record document `param` (`$1`, `$2`): the column of
/// `jsonb_to_record(...) AS x`, except for a `jsonb` column, which reads its key with `->`: the
/// record function turns a JSON null into SQL NULL, and `->` keeps `'null'` apart from an absent
/// key (D104 Decision 2, amended 2026-12-02, OR-47).
fn source_expr(spec: &TypedSpec, c: &str, param: &str) -> String {
    match spec.field(c) {
        Some(f) if f.ty == PgType::Jsonb => format!("({param}::jsonb) -> {}", lit(c)),
        _ => format!("x.{}", q(c)),
    }
}

/// `jsonb_to_record(...) AS x(col type, ...)` over the named columns.
fn record_def(spec: &TypedSpec, cols: &[&str]) -> String {
    let defs: Vec<String> = cols
        .iter()
        .map(|c| {
            if *c == "id" {
                format!("\"id\" {}", id_sql_type(spec))
            } else {
                let ty = spec
                    .field(c)
                    .map_or_else(|| "text".to_string(), |f| f.ty.sql());
                format!("{} {ty}", q(c))
            }
        })
        .collect();
    defs.join(", ")
}

// ---- DDL ---------------------------------------------------------------------------------------

fn default_sql(ty: &PgType, d: &DefaultForm) -> String {
    match d {
        DefaultForm::Now => "now()".into(),
        DefaultForm::CurrentDate => "CURRENT_DATE".into(),
        DefaultForm::DateInZone(z) => format!("(now() AT TIME ZONE {})::date", lit(z)),
        DefaultForm::RandomUuid => "gen_random_uuid()".into(),
        DefaultForm::Literal(v) => match (ty, v) {
            (PgType::SmallInt | PgType::Integer | PgType::BigInt, J::Number(n)) => {
                format!("{n}::{}", ty.sql())
            }
            (PgType::Boolean, J::Bool(b)) => b.to_string(),
            (PgType::Jsonb, v) => format!("{}::jsonb", lit(&v.to_string())),
            (PgType::TextArray, J::Array(a)) => {
                // `TypedSpec::new` has refused a default with an element that is not text.
                let items: Vec<String> = a
                    .iter()
                    .map(|e| lit(e.as_str().unwrap_or_default()))
                    .collect();
                format!("ARRAY[{}]::text[]", items.join(", "))
            }
            (_, J::String(s)) => format!("{}::{}", lit(s), ty.sql()),
            (_, other) => format!("{}::{}", lit(&other.to_string()), ty.sql()),
        },
    }
}

fn column_ddl(f: &TypedField) -> String {
    let mut s = format!("{} {}", q(&f.name), f.ty.sql());
    if let Some(c) = &f.collation {
        s.push_str(&format!(" COLLATE \"{c}\""));
    }
    if let Some(g) = &f.generated {
        s.push_str(&format!(" GENERATED ALWAYS AS ({}) STORED", g.sql()));
    } else if let Some(i) = f.identity {
        s.push_str(match i {
            Identity::Always => " GENERATED ALWAYS AS IDENTITY",
            Identity::ByDefault => " GENERATED BY DEFAULT AS IDENTITY",
        });
    } else if let Some(d) = &f.default {
        s.push_str(&format!(" DEFAULT {}", default_sql(&f.ty, d)));
    }
    if f.not_null {
        s.push_str(" NOT NULL");
    }
    s
}

/// The sequence that a `sequence` key owns and draws from.
fn key_sequence(spec: &TypedSpec) -> String {
    q(&format!(
        "{}_id_seq",
        spec.model.chars().take(56).collect::<String>()
    ))
}

fn short_hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes())
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The statements that make the enum types, the sequence, the table and its indexes. `record_seq`
/// is the sequence behind `obop_record.seq`, so that one counter orders every record.
pub(crate) fn ddl(spec: &TypedSpec, record_seq: &str) -> Vec<String> {
    let mut out = Vec::new();
    let t = q(&spec.model);
    let id = match spec.id_default {
        IdDefault::None => format!("\"id\" {} NOT NULL", id_sql_type(spec)),
        IdDefault::Uuid => "\"id\" uuid NOT NULL DEFAULT gen_random_uuid()".to_string(),
        IdDefault::Sequence => format!(
            "\"id\" {} NOT NULL DEFAULT nextval('{}'::regclass)",
            id_sql_type(spec),
            key_sequence(spec)
        ),
        IdDefault::Identity => format!("\"id\" {} GENERATED ALWAYS AS IDENTITY", id_sql_type(spec)),
        IdDefault::IdentityByDefault => {
            format!(
                "\"id\" {} GENERATED BY DEFAULT AS IDENTITY",
                id_sql_type(spec)
            )
        }
    };
    if spec.id_default == IdDefault::Sequence {
        out.push(format!(
            "CREATE SEQUENCE {} AS {}",
            key_sequence(spec),
            id_sql_type(spec)
        ));
    }
    let mut cols = vec![id];
    cols.extend(spec.fields.iter().map(column_ddl));
    cols.push(format!(
        "\"obop_seq\" bigint NOT NULL DEFAULT nextval({}::regclass)",
        lit(record_seq)
    ));
    cols.push("PRIMARY KEY (\"id\")".into());
    out.push(format!("CREATE TABLE {t} ({})", cols.join(", ")));
    if spec.id_default == IdDefault::Sequence {
        out.push(format!(
            "ALTER SEQUENCE {} OWNED BY {t}.\"id\"",
            key_sequence(spec)
        ));
    }
    let h = short_hash(&spec.model);
    out.push(format!(
        "CREATE INDEX \"obop_tx_{h}_seq\" ON {t} (\"obop_seq\")"
    ));
    if spec.id_type == IdType::Text {
        out.push(format!(
            "CREATE INDEX \"obop_tx_{h}_idc\" ON {t} ((\"id\" COLLATE \"C\"))"
        ));
    }
    out
}

pub(crate) fn enum_ddl(e: &crate::typed::EnumDef) -> String {
    let labels: Vec<String> = e.labels.iter().map(|l| lit(l)).collect();
    format!("CREATE TYPE {} AS ENUM ({})", q(&e.name), labels.join(", "))
}

// ---- statements --------------------------------------------------------------------------------

const A: &str = "t";

fn id_param(spec: &TypedSpec, n: usize) -> String {
    match spec.id_type {
        IdType::Text => format!("${n}::text"),
        _ => format!("(${n}::text)::{}", id_sql_type(spec)),
    }
}

/// `SELECT id, document` of the rows of the table in insertion order (`WHERE` and more appended).
fn select_rows(spec: &TypedSpec) -> String {
    format!(
        "SELECT {A}.\"id\"::text, {} FROM {} {A}",
        doc_expr(spec, A),
        q(&spec.model)
    )
}

fn fields_of(v: J) -> Result<Fields> {
    crate::pg::pg_fields(v)
}

pub(crate) fn get(c: &mut Client, spec: &TypedSpec, id: &str, lock: bool) -> PR<Option<Fields>> {
    let Ok(id) = spec.canon_id(id) else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT {} FROM {} {A} WHERE {A}.\"id\" = {}{}",
        doc_expr(spec, A),
        q(&spec.model),
        id_param(spec, 1),
        if lock { " FOR UPDATE" } else { "" }
    );
    let row = c.query_opt(&sql, &[&id])?;
    Ok(row.map(|r| fields_of(r.get::<_, J>(0))).transpose()?)
}

pub(crate) fn list(c: &mut Client, spec: &TypedSpec) -> PR<Vec<(String, Fields)>> {
    let sql = format!("{} ORDER BY {A}.\"obop_seq\"", select_rows(spec));
    let rows = c.query(&sql, &[])?;
    rows.into_iter()
        .map(|r| Ok((r.get::<_, String>(0), fields_of(r.get::<_, J>(1))?)))
        .collect()
}

pub(crate) fn scan_sql(spec: &TypedSpec) -> String {
    format!("{} ORDER BY {A}.\"obop_seq\"", select_rows(spec))
}

pub(crate) fn count(c: &mut Client, spec: &TypedSpec) -> PR<usize> {
    let r = c.query_one(&format!("SELECT count(*) FROM {}", q(&spec.model)), &[])?;
    Ok(r.get::<_, i64>(0) as usize)
}

/// What an `INSERT` of one record names: its canonical id, the columns it writes (the id first,
/// then each given column that the database does not compute), whether it overrides an identity,
/// and the object that `jsonb_to_record` takes apart. Two records with the same `cols` and
/// `overriding` go through the same statement text, which is what lets a restore write many in
/// one statement.
pub(crate) struct Shape {
    pub(crate) id: String,
    pub(crate) cols: Vec<String>,
    pub(crate) overriding: bool,
    pub(crate) obj: Fields,
}

/// A create (`restoring` false) names the columns the record gives: a column it leaves out gets
/// its default, as an `INSERT` that does not name it does.
///
/// A restore (`restoring` true) writes back what a backup holds, and the document of a row leaves
/// out exactly its NULL columns ([`doc_expr`]): so an absent field is NULL there, also in a column
/// that has a default (W63, H-16: a nullable `qty integer DEFAULT 1` that held NULL used to come
/// back as 1). A restore therefore names every column that the database does not compute and that
/// has no identity, whether or not the record gives it; `jsonb_to_record` gives NULL for a missing
/// key, and `->` does the same for a `json` column, whose JSON null stays apart because the record
/// gives it as a value (D104 Decision 2, OR-47). The one exception is a `NOT NULL` column with a
/// default: a backup of a typed table always gives it, and a record that leaves it out (a document
/// written before the model had its table) keeps getting the default, as before, rather than a
/// NULL that the column refuses. An identity column is `NOT NULL` too and is left to its sequence
/// when absent.
///
/// `list_plain` is for a restore that writes many records in one statement: by the rule above,
/// records that differ only in which nullable columns are NULL share one statement.
pub(crate) fn shape(
    spec: &TypedSpec,
    id: &str,
    fields: &Fields,
    restoring: bool,
    list_plain: bool,
) -> Result<Shape> {
    let id = spec
        .canon_id(id)
        .map_err(|e| format!("{} {id}: the id {e}", spec.model))?;
    let mut obj = Fields::new();
    obj.insert("id".into(), J::String(id.clone()));
    let mut cols: Vec<String> = vec!["id".into()];
    if list_plain || restoring {
        for f in &spec.fields {
            if f.generated.is_some() {
                continue;
            }
            if let Some(v) = fields.get(&f.name) {
                cols.push(f.name.clone());
                obj.insert(f.name.clone(), v.clone());
            } else if f.identity.is_none() && (f.default.is_none() || (restoring && !f.not_null)) {
                // Absent: NULL. A column without a default is NULL whether or not it is named;
                // naming it keeps the records of a run in one statement.
                cols.push(f.name.clone());
            }
        }
    } else {
        for (k, v) in fields {
            let Some(f) = spec.field(k) else { continue };
            if f.generated.is_some() {
                continue;
            }
            cols.push(f.name.clone());
            obj.insert(k.clone(), v.clone());
        }
    }
    let always = spec
        .fields
        .iter()
        .any(|f| f.identity == Some(Identity::Always) && fields.contains_key(&f.name));
    let overriding = (restoring && (spec.id_default == IdDefault::Identity || always))
        || spec.id_default == IdDefault::Identity
        || always;
    Ok(Shape {
        id,
        cols,
        overriding,
        obj,
    })
}

/// `INSERT` of one record under its id. `restoring` writes an `identity always` column too.
pub(crate) fn insert(
    c: &mut Client,
    spec: &TypedSpec,
    id: &str,
    fields: &Fields,
    restoring: bool,
) -> PR<()> {
    let s = shape(spec, id, fields, restoring, false)?;
    let cols: Vec<&str> = s.cols.iter().map(String::as_str).collect();
    let list: Vec<String> = cols.iter().map(|c| q(c)).collect();
    let src: Vec<String> = cols.iter().map(|c| source_expr(spec, c, "$1")).collect();
    let sql = format!(
        "INSERT INTO {} ({}){} SELECT {} FROM jsonb_to_record($1::jsonb) AS x({})",
        q(&spec.model),
        list.join(", "),
        if s.overriding {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        },
        src.join(", "),
        record_def(spec, &cols)
    );
    c.execute(&sql, &[&J::Object(s.obj)])?;
    Ok(())
}

/// `INSERT` of many records of one [`Shape`] in one statement: `$1` is `objs`, a JSON array of their
/// objects, taken apart in array order (`WITH ORDINALITY ... ORDER BY`), so the sequences of the
/// table draw in the order of the array, as a loop of [`insert`] would draw. Each value goes
/// through the same expression as in `insert`.
pub(crate) fn insert_many(
    c: &mut Client,
    spec: &TypedSpec,
    cols: &[String],
    overriding: bool,
    objs: &J,
) -> PR<()> {
    let cols: Vec<&str> = cols.iter().map(String::as_str).collect();
    let list: Vec<String> = cols.iter().map(|c| q(c)).collect();
    let src: Vec<String> = cols.iter().map(|c| source_expr(spec, c, "e.v")).collect();
    let sql = format!(
        "INSERT INTO {} ({}){} SELECT {} FROM jsonb_array_elements($1::jsonb) WITH ORDINALITY AS e(v, ord)          CROSS JOIN LATERAL jsonb_to_record(e.v) AS x({}) ORDER BY e.ord",
        q(&spec.model),
        list.join(", "),
        if overriding {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        },
        src.join(", "),
        record_def(spec, &cols)
    );
    c.execute(&sql, &[objs])?;
    Ok(())
}

/// The documents of the records with these canonical ids, in the order of `ids` (`None` where a
/// record is missing): what a restore reads back to compare the columns that the database
/// computes, for many records in one statement.
pub(crate) fn get_many(
    c: &mut Client,
    spec: &TypedSpec,
    ids: &[String],
) -> PR<Vec<Option<Fields>>> {
    let key = match spec.id_type {
        IdType::Text => "u.s".to_string(),
        _ => format!("(u.s)::{}", id_sql_type(spec)),
    };
    let sql = format!(
        "SELECT u.ord::bigint, {} FROM unnest($1::text[]) WITH ORDINALITY AS u(s, ord)          JOIN {} {A} ON {A}.\"id\" = {key}",
        doc_expr(spec, A),
        q(&spec.model)
    );
    let mut out: Vec<Option<Fields>> = vec![None; ids.len()];
    for r in c.query(&sql, &[&ids])? {
        let ord = r.get::<_, i64>(0) as usize;
        if let Some(slot) = ord.checked_sub(1).and_then(|i| out.get_mut(i)) {
            *slot = Some(fields_of(r.get::<_, J>(1))?);
        }
    }
    Ok(out)
}

/// Replace the writable columns of a record by `fields` (a column that `fields` leaves out
/// becomes NULL).
pub(crate) fn put(c: &mut Client, spec: &TypedSpec, id: &str, fields: &Fields) -> PR<u64> {
    let id = spec
        .canon_id(id)
        .map_err(|e| format!("{} {id}: the id {e}", spec.model))?;
    let cols: Vec<&TypedField> = spec.fields.iter().filter(|f| !f.read_only()).collect();
    let names: Vec<&str> = cols.iter().map(|f| f.name.as_str()).collect();
    let mut obj = Fields::new();
    for f in &cols {
        if let Some(v) = fields.get(&f.name) {
            obj.insert(f.name.clone(), v.clone());
        }
    }
    if cols.is_empty() {
        return Ok(u64::from(get(c, spec, &id, false)?.is_some()));
    }
    let sets: Vec<String> = names
        .iter()
        .map(|n| format!("{} = {}", q(n), source_expr(spec, n, "$2")))
        .collect();
    let sql = format!(
        "UPDATE {} SET {} FROM jsonb_to_record($2::jsonb) AS x({}) WHERE {}.\"id\" = {}",
        q(&spec.model),
        sets.join(", "),
        record_def(spec, &names),
        q(&spec.model),
        id_param(spec, 1)
    );
    Ok(c.execute(&sql, &[&id, &J::Object(obj)])?)
}

pub(crate) fn delete(c: &mut Client, spec: &TypedSpec, id: &str) -> PR<u64> {
    let Ok(id) = spec.canon_id(id) else {
        return Ok(0);
    };
    let sql = format!(
        "DELETE FROM {} WHERE \"id\" = {}",
        q(&spec.model),
        id_param(spec, 1)
    );
    Ok(c.execute(&sql, &[&id])?)
}

/// A compare-and-set of a text column.
pub(crate) fn swap(
    c: &mut Client,
    spec: &TypedSpec,
    id: &str,
    field: &str,
    old: &str,
    new: &str,
) -> PR<u64> {
    let Some(f) = spec.field(field) else {
        return Ok(0);
    };
    if !f.ty.is_text() || f.read_only() {
        return Ok(0);
    }
    let Ok(id) = spec.canon_id(id) else {
        return Ok(0);
    };
    let sql = format!(
        "UPDATE {t} SET {col} = $3::text WHERE \"id\" = {} AND {col} = $2::text",
        id_param(spec, 1),
        t = q(&spec.model),
        col = q(field)
    );
    Ok(c.execute(&sql, &[&id, &old, &new])?)
}

/// The statement of an export over every record of every model in `specs` and `obop_record`,
/// after `$1`, in the order of `seq`, at most `$2` rows.
pub(crate) fn export_sql(specs: &[Arc<TypedSpec>]) -> String {
    let mut parts = vec!["SELECT seq, model, id, data FROM obop_record".to_string()];
    for s in specs {
        parts.push(format!(
            "SELECT {A}.\"obop_seq\", {}::text, {A}.\"id\"::text, {} FROM {} {A}",
            lit(&s.model),
            doc_expr(s, A),
            q(&s.model)
        ));
    }
    format!(
        "SELECT seq, model, id, data FROM ({}) u WHERE seq > $1 ORDER BY seq LIMIT $2",
        parts.join(" UNION ALL ")
    )
}

/// After a restore: every sequence and identity of the table past its largest key.
pub(crate) fn reset_sequences(c: &mut Client, spec: &TypedSpec) -> PR<()> {
    let t = q(&spec.model);
    let mut cols: Vec<&str> = Vec::new();
    if matches!(
        spec.id_default,
        IdDefault::Sequence | IdDefault::Identity | IdDefault::IdentityByDefault
    ) {
        cols.push("id");
    }
    cols.extend(
        spec.fields
            .iter()
            .filter(|f| f.identity.is_some())
            .map(|f| f.name.as_str()),
    );
    for col in cols {
        let sql = format!(
            "SELECT setval(pg_get_serial_sequence({}, {}), GREATEST(coalesce((SELECT max({}) FROM {t}), 0), 1), \
             coalesce((SELECT max({}) FROM {t}), 0) >= 1)",
            lit(&t),
            lit(col),
            q(col),
            q(col)
        );
        c.query_one(&sql, &[])?;
    }
    Ok(())
}

/// The next value of the key's sequence or identity.
pub(crate) fn next_key(c: &mut Client, spec: &TypedSpec) -> PR<Option<String>> {
    match spec.id_default {
        IdDefault::Sequence | IdDefault::Identity | IdDefault::IdentityByDefault => {
            let sql = format!(
                "SELECT nextval(pg_get_serial_sequence({}, 'id'))::text",
                lit(&q(&spec.model))
            );
            Ok(Some(c.query_one(&sql, &[])?.get::<_, String>(0)))
        }
        IdDefault::Uuid => {
            let r = c.query_one("SELECT gen_random_uuid()::text", &[])?;
            Ok(Some(r.get::<_, String>(0)))
        }
        IdDefault::None => Ok(None),
    }
}

// ---- the layout of the emitter -----------------------------------------------------------------

/// The typed layout of one model: the second implementation of [`Layout`].
pub(crate) struct TypedLayout {
    pub spec: Arc<TypedSpec>,
}

impl TypedLayout {
    fn col(&self, alias: &str, field: &Ident) -> Result<(&TypedField, String)> {
        let f = self
            .spec
            .field(field.as_str())
            .ok_or_else(|| format!("{} is not a column of {}", field, self.spec.model))?;
        Ok((f, format!("{}.{}", crate::ident(alias)?, q(&f.name))))
    }
}

impl Layout for TypedLayout {
    fn from(&self, alias: &str) -> Result<String> {
        Ok(format!("{} {}", q(&self.spec.model), crate::ident(alias)?))
    }
    fn model(&self, _alias: &str, _model: &Ident) -> Result<String> {
        Ok("TRUE".into())
    }
    fn select(&self, alias: &str) -> Result<String> {
        let a = crate::ident(alias)?;
        Ok(format!("{a}.\"id\"::text, {}", doc_expr(&self.spec, a)))
    }
    fn field(&self, alias: &str, slot: Slot, field: &Ident) -> Result<String> {
        if slot == Slot::Id {
            return self.id(alias);
        }
        let (f, c) = self.col(alias, field)?;
        let mismatch = || {
            Err(format!(
                "the {} slot of {} is not a column of that type",
                slot.name(),
                field
            ))
        };
        Ok(match (slot, &f.ty) {
            (Slot::Raw, PgType::Text) => c,
            // A numeric column of a text field (an unconstrained numeric kept as text) compares
            // as the text the database prints for it, which is the text the document holds.
            (Slot::Raw, PgType::Uuid | PgType::Enum(_) | PgType::Numeric) => {
                format!("({c}::text)")
            }
            (Slot::Str, PgType::Text) => format!("({c} COLLATE \"C\")"),
            (Slot::Str, PgType::Numeric) => format!("(({c}::text) COLLATE \"C\")"),
            // A uuid compares as its lower-case text in byte order, which is its own order; the
            // text form needs no cast of the bound value, so no value can raise in the database.
            (Slot::Str, PgType::Uuid) => format!("(({c}::text) COLLATE \"C\")"),
            (Slot::Str, PgType::Enum(_)) => format!("(({c}::text) COLLATE \"C\")"),
            (Slot::Int, PgType::SmallInt | PgType::Integer | PgType::BigInt) => {
                format!("({c}::bigint)")
            }
            (Slot::Bool, PgType::Boolean) => c,
            (Slot::Date, PgType::Date) => c,
            (Slot::Instant, PgType::Timestamptz) => c,
            (Slot::Dec, PgType::Numeric | PgType::NumericPs { .. }) => c,
            (Slot::Members, PgType::Text) => keyexpr::members_of(&c),
            (Slot::Lower, PgType::Text) => keyexpr::lower_of(&c),
            (Slot::Lower, PgType::Uuid | PgType::Enum(_) | PgType::Numeric) => {
                keyexpr::lower_of(&format!("({c}::text)"))
            }
            _ => return mismatch(),
        })
    }
    fn select_pos(&self, alias: &str, field: &Ident, options: &str) -> Result<String> {
        let raw = self.field(alias, Slot::Raw, field)?;
        Ok(format!("array_position({options}, {raw})"))
    }
    fn id(&self, alias: &str) -> Result<String> {
        let a = crate::ident(alias)?;
        // The id is compared and ordered as text in byte order, whatever the type of the key
        // (D76: every id orders in byte order, so both layouts answer alike).
        Ok(match self.spec.id_type {
            IdType::Text => format!("({a}.\"id\" COLLATE \"C\")"),
            _ => format!("(({a}.\"id\"::text) COLLATE \"C\")"),
        })
    }
    fn out_text(&self, col: &Col, expr: &str) -> String {
        match col {
            Col::Field {
                slot: Slot::Date,
                field,
            } if matches!(
                self.spec.field(field.as_str()).map(|f| &f.ty),
                Some(PgType::Date)
            ) =>
            {
                date_text_sql(expr)
            }
            Col::Field {
                slot: Slot::Instant,
                field,
            } if matches!(
                self.spec.field(field.as_str()).map(|f| &f.ty),
                Some(PgType::Timestamptz)
            ) =>
            {
                instant_text_sql(expr)
            }
            _ => expr.to_string(),
        }
    }
    fn wide_dates(&self) -> bool {
        true
    }
    fn id_cmp(&self, alias: &str) -> Result<String> {
        if self.spec.id_type.is_integer() {
            // One width for the key and the bound value, so that no operand can overflow the key's
            // own type.
            return Ok(format!("({}.\"id\"::bigint)", crate::ident(alias)?));
        }
        self.id(alias)
    }
    fn id_key(&self, alias: &str) -> Result<String> {
        Ok(format!("{}.\"id\"", crate::ident(alias)?))
    }
    fn id_matches(&self, alias: &str, text: &str) -> Result<String> {
        let a = crate::ident(alias)?;
        Ok(match self.spec.id_type {
            IdType::Text => format!("{a}.\"id\" = {text}"),
            IdType::Uuid => format!(
                "{a}.\"id\" = (CASE WHEN {text} ~ '^[0-9a-f]{{8}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{4}}-[0-9a-f]{{12}}$' \
                 THEN ({text})::uuid END)"
            ),
            t => format!(
                "{a}.\"id\" = (CASE WHEN {text} ~ '^(0|-?[1-9][0-9]{{0,17}})$' THEN ({text})::{} END)",
                t.pg().sql()
            ),
        })
    }
    fn insertion(&self, alias: &str) -> Result<String> {
        Ok(format!("{}.\"obop_seq\"", crate::ident(alias)?))
    }
    fn bound_text(&self, col: &Col, ph: &str, list: bool) -> Result<String> {
        // The operand of an integer key is a number the lowering already parsed: read it as one.
        if matches!(col, Col::Id) && self.spec.id_type.is_integer() {
            return Ok(if list {
                format!("({ph}::text[])::bigint[]")
            } else {
                format!("({ph}::text)::bigint")
            });
        }
        // A date or an instant is compared as the column's own type: the lowering only binds a
        // canonical value of these kinds, which the cast reads under every `DateStyle` and
        // `TimeZone`. Everything else stays text.
        let sql_ty = match col {
            Col::Field {
                field,
                slot: Slot::Date | Slot::Instant,
            } => match self.spec.field(field.as_str()).map(|f| &f.ty) {
                Some(PgType::Date) => Some("date"),
                Some(PgType::Timestamptz) => Some("timestamptz"),
                _ => None,
            },
            _ => None,
        };
        Ok(match (sql_ty, list) {
            (None, false) => format!("{ph}::text"),
            (None, true) => format!("{ph}::text[]"),
            (Some(t), false) => format!("({ph}::text)::{t}"),
            (Some(t), true) => format!("({ph}::text[])::{t}[]"),
        })
    }
}

/// The layouts of a statement: the document layout for every model that is not typed.
pub(crate) struct PgLayouts {
    typed: BTreeMap<String, TypedLayout>,
}

impl PgLayouts {
    pub(crate) fn new(specs: Vec<Arc<TypedSpec>>) -> PgLayouts {
        PgLayouts {
            typed: specs
                .into_iter()
                .map(|s| (s.model.clone(), TypedLayout { spec: s }))
                .collect(),
        }
    }
}

impl Layouts for PgLayouts {
    fn of(&self, model: &Ident) -> &dyn Layout {
        match self.typed.get(model.as_str()) {
            Some(t) => t,
            None => &crate::pg_sql::DocLayout,
        }
    }
}

// ---- the catalogue and the table ---------------------------------------------------------------

/// The statement that makes the catalogue of typed tables.
pub(crate) const CATALOGUE_SQL: &str = "CREATE TABLE IF NOT EXISTS obop_layout (
         model      TEXT PRIMARY KEY,
         module     TEXT NOT NULL,
         tbl        TEXT NOT NULL,
         spec       JSONB NOT NULL,
         sha256     TEXT NOT NULL,
         state      TEXT NOT NULL,
         created_at TIMESTAMPTZ NOT NULL DEFAULT now()
     )";

/// Where the records of a model that declares the typed layout are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    /// In its own table.
    Typed,
    /// In `obop_record` as documents, until the conversion of Decision 9 runs: the model holds
    /// documents already, or the process may not make the table.
    Pending,
}

/// Make the typed table of `spec` if it is not there, or check that the one that is there is the
/// one the spec describes. The caller holds the schema lock and a transaction. `make` is false
/// where the process may not run DDL (`Ddl::Never`): then the model is pending, as it is when it
/// already holds documents (D104 Decision 9: the owner runs the conversion).
pub(crate) fn ensure_table(
    c: &mut Client,
    spec: &TypedSpec,
    module: &str,
    make: bool,
) -> Result<Placement> {
    let e = |err: postgres::Error| crate::pgpool::describe(&err);
    let digest = spec.digest();
    let present = crate::pg_swap::relation_present(c, "obop_layout").map_err(e)?;
    let row = if present {
        c.query_opt(
            "SELECT sha256 FROM obop_layout WHERE model = $1",
            &[&spec.model],
        )
        .map_err(e)?
    } else {
        None
    };
    if let Some(r) = row {
        let have: String = r.get(0);
        if have == digest {
            return Ok(Placement::Typed);
        }
        return Err(format!(
            "{}: layout_drift: the typed table was made from another declaration; a change of \
             columns is a package update (not built yet)",
            spec.model
        ));
    }
    let taken = crate::pg_swap::relation_present(c, &spec.model).map_err(e)?;
    if taken {
        return Err(format!(
            "{}: a relation of that name already exists in the database",
            spec.model
        ));
    }
    let rows: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = $1",
            &[&spec.model],
        )
        .map_err(e)?
        .get(0);
    if rows > 0 || !make {
        return Ok(Placement::Pending);
    }
    make_table(c, spec, module, present)?;
    Ok(Placement::Typed)
}

/// The collations a spec names exist and are deterministic: a query on the field compares and
/// orders in it (D104 Decision 5 (c)), and equality in the database must stay byte equality, as
/// it is in memory. The reasons, one per field, never empty strings.
pub(crate) fn collation_problems(c: &mut Client, spec: &TypedSpec) -> Result<Vec<String>> {
    let e = |err: postgres::Error| crate::pgpool::describe(&err);
    let mut out = Vec::new();
    for f in &spec.fields {
        let Some(coll) = &f.collation else { continue };
        let found = c
            .query_opt(
                "SELECT collisdeterministic FROM pg_collation WHERE oid = to_regcollation($1::text)",
                &[&format!("\"{coll}\"")],
            )
            .map_err(e)?;
        match found.map(|r| r.get::<_, bool>(0)) {
            None => out.push(format!(
                "{}.{}: the collation {coll:?} does not exist in this database",
                spec.model, f.name
            )),
            Some(false) => out.push(format!(
                "{}.{}: the collation {coll:?} is not deterministic (it calls different strings equal), and a typed field compares text as bytes",
                spec.model, f.name
            )),
            Some(true) => {}
        }
    }
    Ok(out)
}

/// Make the enum types, the sequence, the table, its indexes and the row of the catalogue of
/// `spec`. The caller holds the schema lock, a transaction, and has checked that nothing of that
/// name is there. `catalogue_present`: the catalogue table exists already.
pub(crate) fn make_table(
    c: &mut Client,
    spec: &TypedSpec,
    module: &str,
    catalogue_present: bool,
) -> Result<()> {
    let e = |err: postgres::Error| crate::pgpool::describe(&err);
    if !catalogue_present {
        c.batch_execute(CATALOGUE_SQL).map_err(e)?;
    }
    if let Some(first) = collation_problems(c, spec)?.into_iter().next() {
        return Err(first);
    }
    for en in &spec.enums {
        let have = c
            .query_opt(
                "SELECT array_agg(e.enumlabel::text ORDER BY e.enumsortorder) FROM pg_enum e JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = $1::text AND t.typnamespace = current_schema()::regnamespace GROUP BY t.oid",
                &[&en.name],
            )
            .map_err(e)?;
        match have {
            Some(r) => {
                let labels: Vec<String> = r.get(0);
                if labels != en.labels {
                    return Err(format!(
                        "{}: the enum type {} exists with other labels",
                        spec.model, en.name
                    ));
                }
            }
            None => c.batch_execute(&enum_ddl(en)).map_err(e)?,
        }
    }
    let record_seq: String = c
        .query_one("SELECT pg_get_serial_sequence('obop_record', 'seq')", &[])
        .map_err(e)?
        .try_get::<_, Option<String>>(0)
        .map_err(e)?
        .ok_or("the sequence of obop_record.seq is missing")?;
    if !record_seq
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || "_.\"".contains(ch))
    {
        return Err("the sequence of obop_record.seq has an unusual name".into());
    }
    for stmt in ddl(spec, &record_seq) {
        c.batch_execute(&stmt)
            .map_err(|err| format!("{}: {}", spec.model, crate::pgpool::describe(&err)))?;
    }
    c.execute(
        "INSERT INTO obop_layout (model, module, tbl, spec, sha256, state) VALUES ($1, $2, $1, $3, $4, 'typed')",
        &[&spec.model, &module, &spec.to_json(), &spec.digest()],
    )
    .map_err(e)?;
    Ok(())
}
