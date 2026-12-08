//! The conversion of a model between the document layout and the typed layout on PostgreSQL
//! (D104 Decision 9, package Q6b), and what keeps the processes that serve the model in step with
//! it (Decision 7).
//!
//! **The swap.** `apply` is one transaction. It takes the model's lock exclusively, so the writes
//! of that model wait (the writes of other models do not), makes the enum types and the table,
//! copies every record through the check of Decision 2 keeping its `seq` as `obop_seq`, sets the
//! sequences past the largest key, compares the model's records as documents on the two sides,
//! deletes the document rows, writes the catalogue row and the ledger row, and commits. A failure
//! or a killed process rolls the whole of it back: the document layout stays as it was. `revert`
//! is the same swap backwards.
//!
//! **Staying in step.** Every write that names a model which declares the typed layout first takes
//! that model's lock shared, then asks the catalogue of the database which of the models the
//! process declares have a table (one look at `pg_class` for all of them). The answer is the truth, so no stored
//! counter is needed: a process whose registry disagrees loads the new place before it writes. A
//! read does the same at most once a second. A write is therefore never made to the old place
//! after a swap committed, and a read of the old place after a commit is empty for at most the
//! second that has not passed (D104, "Built today").
//!
//! Nothing here prints or stores a value of a record: findings carry the record id, the field and
//! the reason.

use crate::pg::Pg;
use crate::pg_typed::{doc_expr, id_sql_type, lit, q, to_doc_value};
use crate::pgpool::{Class, PErr, PR};
use crate::typed::{IdDefault, Identity, PgType, TypedField, TypedSpec};
use crate::{
    Fields, J, LAYOUT_LIST_MAX, LayoutDirection, LayoutFinding, LayoutPlan, LayoutRow, Result,
    SwapDone, SwapOptions,
};
use postgres::Client;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The first integer of the two-integer advisory keys that pause the writes of a model. Another
/// key space than the stripes of a batch (`0x6f62`) and the one-integer keys of `Backend::lock`.
const LAYOUT_LOCK_NAMESPACE: i32 = 0x6c79;

/// How often a read asks the database whether a model moved.
const FRESH_EVERY: Duration = Duration::from_secs(1);

/// Records copied by one statement.
const COPY_BATCH: i64 = 1000;

fn e(err: postgres::Error) -> String {
    crate::pgpool::describe(&err)
}

/// The advisory key of a model: a 32-bit FNV-1a hash of its name.
pub(crate) fn model_key(model: &str) -> i32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in model.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h as i32
}

/// What the error of a read says when the registry of the process is stale: [`Pg::moved`] looks
/// for it.
pub(crate) const LAYOUT_MOVED: &str = "the model changed place since this process looked";

/// Take the lock of each model shared, in ascending key order. A swap holds it exclusively, so a
/// write that names the model waits for the swap.
pub(crate) fn lock_models(c: &mut Client, models: &[&str]) -> PR<()> {
    let mut keys: Vec<i32> = models.iter().map(|m| model_key(m)).collect();
    keys.sort_unstable();
    keys.dedup();
    if !keys.is_empty() {
        c.execute(
            "SELECT pg_advisory_xact_lock_shared($1, k)
             FROM (SELECT k FROM unnest($2::int4[]) AS t(k) ORDER BY k) s",
            &[&LAYOUT_LOCK_NAMESPACE, &keys],
        )?;
    }
    Ok(())
}

/// Which of the named relations exist, asked of the catalogue tables under the snapshot of this
/// statement. `to_regclass` is not used for this: it reads the cache of the session, and a session
/// that looked for the name before it existed keeps answering "no" inside a transaction that began
/// before the table was committed (a write that waited for a swap's lock is exactly that).
pub(crate) fn relations_present(
    c: &mut impl postgres::GenericClient,
    names: &[String],
) -> std::result::Result<BTreeSet<String>, postgres::Error> {
    Ok(c.query(
        "SELECT t.m FROM unnest($1::text[]) AS t(m) WHERE EXISTS (
             SELECT 1 FROM pg_catalog.pg_class k
             JOIN pg_catalog.pg_namespace n ON n.oid = k.relnamespace
             WHERE k.relname = t.m AND n.nspname = ANY (pg_catalog.current_schemas(false)))",
        &[&names],
    )?
    .iter()
    .map(|r| r.get::<_, String>(0))
    .collect())
}

/// One relation: see [`relations_present`].
pub(crate) fn relation_present(
    c: &mut impl postgres::GenericClient,
    name: &str,
) -> std::result::Result<bool, postgres::Error> {
    Ok(!relations_present(c, &[name.to_string()])?.is_empty())
}

// ---- staying in step -----------------------------------------------------------------------------

impl Pg {
    /// Load the place of every model this process declares from the catalogue of the database: a
    /// model has a table, or it holds documents. Called on the connection of a write, after the
    /// model's lock was taken, and by reads that have not looked for a second.
    pub(crate) fn refresh_layouts(&self, c: &mut Client) -> Result<()> {
        let declared = self.typed.declared();
        if declared.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = declared.iter().map(|s| s.model.clone()).collect();
        let have = relations_present(c, &names).map_err(e)?;
        for spec in declared {
            let in_table = have.contains(&spec.model);
            let typed_now = self.typed.get(&spec.model).is_some();
            if in_table == typed_now {
                continue;
            }
            if in_table {
                let catalogue = relation_present(c, "obop_layout").map_err(e)?;
                let sha: Option<String> = if catalogue {
                    c.query_opt(
                        "SELECT sha256 FROM obop_layout WHERE model = $1",
                        &[&spec.model],
                    )
                    .map_err(e)?
                    .map(|r| r.get(0))
                } else {
                    None
                };
                match sha {
                    Some(d) if d == spec.digest() => self.typed.set((*spec).clone()),
                    Some(_) => {
                        return Err(format!(
                            "{}: layout_drift: the typed table was made from another declaration",
                            spec.model
                        ));
                    }
                    // A relation of that name that the catalogue does not list is not this
                    // model's table: the model stays documents, and the plan says what is in the way.
                    None => {}
                }
            } else {
                let module = self.typed.module_of(&spec.model).unwrap_or_default();
                self.typed.set_pending(spec, &module);
            }
        }
        Ok(())
    }

    /// Check, on the connection and the snapshot of a read that must not miss a model, that the
    /// catalogue of the database and this process's registry agree about where each declared
    /// model is. When a swap committed since the registry was loaded they do not, and the answer
    /// is the error that [`Pg::moved`] looks for: it loads the new places and runs the read again.
    /// An export or a count built from the stale registry would leave a whole model out and say
    /// nothing, so these reads do not rely on the one-second look of [`Pg::fresh`].
    pub(crate) fn check_layout(&self, c: &mut impl postgres::GenericClient) -> PR<()> {
        let declared = self.typed.declared();
        if declared.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = declared.iter().map(|s| s.model.clone()).collect();
        let have = relations_present(c, &names).map_err(|err| PErr::Msg(e(err)))?;
        for spec in declared {
            let in_table = have.contains(&spec.model);
            let typed_now = self.typed.get(&spec.model).is_some();
            if in_table == typed_now {
                continue;
            }
            if in_table {
                // A relation of that name that the catalogue does not list is not the model's
                // table: the model stays documents, as `refresh_layouts` reads it.
                let listed = relation_present(c, "obop_layout").map_err(|err| PErr::Msg(e(err)))?
                    && c.query_opt("SELECT 1 FROM obop_layout WHERE model = $1", &[&spec.model])
                        .map_err(|err| PErr::Msg(e(err)))?
                        .is_some();
                if !listed {
                    continue;
                }
            }
            return Err(PErr::Msg(format!("{}: {LAYOUT_MOVED}", spec.model)));
        }
        Ok(())
    }

    /// A read that has not looked for a second looks whether a model moved. A failure to look is
    /// not the read's: the next write or read asks again.
    pub(crate) fn fresh(&self) {
        if !self.typed.any_declared() {
            return;
        }
        {
            let mut last = self.layout_probe.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_some_and(|t| t.elapsed() < FRESH_EVERY) {
                return;
            }
            *last = Some(Instant::now());
        }
        let _ = self
            .main
            .run(Class::Point, |c| self.refresh_layouts(c).map_err(PErr::Msg));
    }

    /// Run a read, or a write that routes on this process's registry. If the database says a
    /// relation is missing (SQLSTATE 42P01) and this process declares a typed model, the model
    /// moved since the process last looked (a `revert` dropped the table it still queries): look
    /// again and run it once more. The error is raised when the statement is planned, before any
    /// row was seen or any change made, so a second run repeats nothing. Any other error, and a
    /// second 42P01, is the caller's.
    pub(crate) fn moved<T>(&self, mut f: impl FnMut() -> Result<T>) -> Result<T> {
        match f() {
            Err(m)
                if self.typed.any_declared()
                    && (m.contains("(SQLSTATE 42P01)") || m.contains(LAYOUT_MOVED)) =>
            {
                if self.refresh_now().is_err() {
                    return Err(m);
                }
                f()
            }
            r => r,
        }
    }

    fn refresh_now(&self) -> Result<()> {
        self.main
            .run(Class::Point, |c| self.refresh_layouts(c).map_err(PErr::Msg))
    }

    pub(crate) fn layout_rows(&self) -> Result<Vec<LayoutRow>> {
        self.refresh_now()?;
        let mut rows: Vec<LayoutRow> = Vec::new();
        for spec in self.typed.all() {
            rows.push(LayoutRow {
                module: self.typed.module_of(&spec.model).unwrap_or_default(),
                model: spec.model.clone(),
                typed: true,
                spec,
            });
        }
        for p in self.typed.pending_all() {
            rows.push(LayoutRow {
                model: p.spec.model.clone(),
                module: p.module,
                typed: false,
                spec: p.spec,
            });
        }
        rows.sort_by(|a, b| a.model.cmp(&b.model));
        Ok(rows)
    }

    /// The spec of `model` and whether it is in its table, after looking at the database.
    fn layout_of(&self, model: &str) -> Result<(Arc<TypedSpec>, String, bool)> {
        self.refresh_now()?;
        if let Some(s) = self.typed.get(model) {
            return Ok((s, self.typed.module_of(model).unwrap_or_default(), true));
        }
        match self.typed.pending(model) {
            Some(p) => Ok((p.spec, p.module, false)),
            None => Err(format!(
                "{model} does not declare the typed layout in this process (its package says layout = \"typed\" and is installed)"
            )),
        }
    }
}

// ---- reading a record for the table ----------------------------------------------------------------

/// What the check of Decision 2 finds in the records it is given.
#[derive(Default)]
struct Found {
    refused: Vec<LayoutFinding>,
    other_form: Vec<LayoutFinding>,
    null_keys: u64,
    more: bool,
    refused_n: u64,
    other_n: u64,
}

impl Found {
    fn refuse(&mut self, id: &str, field: &str, reason: &str) {
        self.refused_n += 1;
        if self.refused.len() < LAYOUT_LIST_MAX {
            self.refused.push(LayoutFinding {
                id: id.into(),
                field: field.into(),
                reason: reason.into(),
            });
        } else {
            self.more = true;
        }
    }
    fn other(&mut self, id: &str, field: &str, reason: &str) {
        self.other_n += 1;
        if self.other_form.len() < LAYOUT_LIST_MAX {
            self.other_form.push(LayoutFinding {
                id: id.into(),
                field: field.into(),
                reason: reason.into(),
            });
        } else {
            self.more = true;
        }
    }
    fn any(&self) -> bool {
        self.refused_n > 0 || self.other_n > 0
    }
}

/// One record ready for the table: the object `jsonb_to_recordset` reads, and what the document
/// claims for the generated fields (the database computes them; the claim is compared).
struct Prepared {
    object: J,
    id: String,
    claims: Fields,
}

/// The record `id` of `doc` as the table would hold it, listing in `found` everything the
/// conversion must not do silently: a key the model does not declare, a value its kind cannot
/// hold, a value that would be held in another form, an id the key cannot be, a required field
/// without a value. Never a value.
fn prepare(spec: &TypedSpec, seq: i64, id: &str, doc: &Fields, found: &mut Found) -> Prepared {
    let mut object = Fields::new();
    let mut claims = Fields::new();
    match spec.canon_id(id) {
        Ok(c) => {
            if c != id {
                found.other(id, "id", "would be held in another form by the key");
            }
            object.insert("id".into(), J::String(c));
        }
        Err(why) => {
            found.refuse(id, "id", &format!("the key cannot hold it: it {why}"));
            object.insert("id".into(), J::String(id.into()));
        }
    }
    for (k, v) in doc {
        if v.is_null() {
            if spec.keeps_null(k) {
                // A JSON null of a `json` field is a value: the column holds `'null'` (OR-47).
                object.insert(k.clone(), json_cell(v.clone()));
            } else {
                // Also the null of a key the model does not declare: that is what a package
                // migration's drop_field leaves, and it holds no value to lose.
                found.null_keys += 1;
            }
            continue;
        }
        let Some(f) = spec.field(k) else {
            found.refuse(id, k, "is not a field of this typed model");
            continue;
        };
        match spec.canon_reason(k, v) {
            Err(why) => found.refuse(id, k, why),
            Ok(c) => {
                if c != *v {
                    found.other(id, k, "would be held in another form by its column");
                }
                if f.generated.is_some() {
                    claims.insert(k.clone(), c);
                } else if f.ty == PgType::Jsonb {
                    object.insert(k.clone(), json_cell(c));
                } else {
                    object.insert(k.clone(), c);
                }
            }
        }
    }
    for f in &spec.fields {
        if f.generated.is_some() {
            continue;
        }
        // A JSON null of a `json` field is a value, and the `'null'` it is held as satisfies
        // NOT NULL (OR-47, 2026-12-04); an absent key, and a null of any other kind, do not.
        let present = doc
            .get(&f.name)
            .is_some_and(|v| !v.is_null() || spec.keeps_null(&f.name));
        if !present && (f.not_null || f.identity.is_some()) {
            found.refuse(
                id,
                &f.name,
                "is required by its column and the record has no value",
            );
        }
    }
    object.insert("obop_seq".into(), J::from(seq));
    Prepared {
        object: J::Object(object),
        id: id.to_string(),
        claims,
    }
}

/// A value for a `json` column inside the object `jsonb_to_recordset` reads. The record function
/// turns a JSON null into SQL NULL, so the value rides in a wrapper and the insert takes it out
/// with `->`, which keeps `'null'` apart from an absent key (as `source_expr` does for a write).
fn json_cell(v: J) -> J {
    let mut m = Fields::new();
    m.insert("v".into(), v);
    J::Object(m)
}

fn insert_sql(spec: &TypedSpec) -> String {
    let cols: Vec<&TypedField> = spec
        .fields
        .iter()
        .filter(|f| f.generated.is_none())
        .collect();
    let mut names = vec!["\"id\"".to_string()];
    names.extend(cols.iter().map(|f| q(&f.name)));
    names.push("\"obop_seq\"".into());
    let mut defs = vec![format!("\"id\" {}", id_sql_type(spec))];
    defs.extend(
        cols.iter()
            .map(|f| format!("{} {}", q(&f.name), f.ty.sql())),
    );
    defs.push("\"obop_seq\" bigint".into());
    let src: Vec<String> = names
        .iter()
        .map(|n| {
            if cols
                .iter()
                .any(|f| f.ty == PgType::Jsonb && &q(&f.name) == n)
            {
                format!("x.{n} -> {}", lit("v"))
            } else {
                format!("x.{n}")
            }
        })
        .collect();
    let overriding = spec.id_default == IdDefault::Identity
        || cols.iter().any(|f| f.identity == Some(Identity::Always));
    format!(
        "INSERT INTO {} ({}){} SELECT {} FROM jsonb_to_recordset($1::jsonb) AS x({})",
        q(&spec.model),
        names.join(", "),
        if overriding {
            " OVERRIDING SYSTEM VALUE"
        } else {
            ""
        },
        src.join(", "),
        defs.join(", ")
    )
}

/// The generated fields of the rows with these `obop_seq` values, as the database computed them:
/// `id`, then one JSON object of the non-null generated columns in the form of the document.
fn generated_sql(spec: &TypedSpec) -> String {
    let parts: Vec<String> = spec
        .fields
        .iter()
        .filter(|f| f.generated.is_some())
        .map(|f| {
            let c = format!("t.{}", q(&f.name));
            format!(
                "(CASE WHEN {c} IS NULL THEN '{{}}'::jsonb ELSE jsonb_build_object({}::text, {}) END)",
                lit(&f.name),
                to_doc_value(&f.ty, &c)
            )
        })
        .collect();
    format!(
        "SELECT t.\"id\"::text, {} FROM {} t WHERE t.\"obop_seq\" = ANY($1::bigint[])",
        parts.join(" || "),
        q(&spec.model)
    )
}

/// Compare the claims of the documents for generated fields with the values the database
/// computed for the rows just copied.
fn compare_generated(
    c: &mut Client,
    spec: &TypedSpec,
    batch: &[Prepared],
    seqs: &[i64],
    found: &mut Vec<LayoutFinding>,
) -> PR<()> {
    let rows = c.query(&generated_sql(spec), &[&seqs])?;
    let mut computed: std::collections::BTreeMap<String, Fields> = Default::default();
    for r in rows {
        let id: String = r.get(0);
        if let J::Object(m) = r.get::<_, J>(1) {
            computed.insert(id, m);
        }
    }
    for p in batch {
        // The id the table holds is the canonical one; the batch keeps the record's own id for
        // messages, so look the computed row up by the canonical one in the object.
        let key = p.object["id"].as_str().unwrap_or(&p.id).to_string();
        let have = computed.get(&key);
        for f in spec.fields.iter().filter(|f| f.generated.is_some()) {
            let claim = p.claims.get(&f.name);
            let comp = have.and_then(|h| h.get(&f.name));
            if claim != comp {
                found.push(LayoutFinding {
                    id: p.id.clone(),
                    field: f.name.clone(),
                    reason: "the stored value differs from what the generated expression gives"
                        .into(),
                });
            }
        }
    }
    Ok(())
}

// ---- the plan -------------------------------------------------------------------------------------------

fn plan_id(model: &str, direction: LayoutDirection, digest: &str, records: u64) -> String {
    use sha2::{Digest, Sha256};
    let text = format!(
        "obop-layout-plan/v1\n{model}\n{}\n{digest}\n{records}\n",
        direction.as_str()
    );
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A relation or an enum type in the way, and the collations: what the environment says.
fn environment(c: &mut Client, spec: &TypedSpec, plan: &mut LayoutPlan) -> PR<()> {
    let taken = relation_present(c, &spec.model)?;
    if taken {
        plan.environment.push(format!(
            "{}: a relation of that name already exists in the database",
            spec.model
        ));
    }
    plan.environment
        .extend(crate::pg_typed::collation_problems(c, spec)?);
    for f in &spec.fields {
        let Some(coll) = &f.collation else { continue };
        if let Some(r) = c.query_opt(
            "SELECT collprovider::text, coalesce(collcollate, colllocale, ''), coalesce(collversion, '') \
             FROM pg_collation WHERE oid = to_regcollation($1::text)",
            &[&format!("\"{coll}\"")],
        )? {
            plan.collations.push(format!(
                "{}.{}: collation {coll} (provider {}, locale {}, library version {})",
                spec.model,
                f.name,
                r.get::<_, String>(0),
                r.get::<_, String>(1),
                r.get::<_, String>(2)
            ));
        }
    }
    for en in &spec.enums {
        if let Some(r) = c.query_opt(
            "SELECT array_agg(e.enumlabel::text ORDER BY e.enumsortorder) FROM pg_enum e \
             JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = $1::text AND \
             t.typnamespace = current_schema()::regnamespace GROUP BY t.oid",
            &[&en.name],
        )? {
            let labels: Vec<String> = r.get(0);
            if labels != en.labels {
                plan.environment.push(format!(
                    "{}: the enum type {} exists with other labels",
                    spec.model, en.name
                ));
            }
        }
    }
    let stray: i64 = c
        .query_one(
            "SELECT count(*) FROM obop_record WHERE model = $1",
            &[&spec.model],
        )?
        .get(0);
    if plan.revert && stray > 0 {
        plan.environment.push(format!(
            "{}: {stray} document rows of this model exist beside its table (layout_stray_rows)",
            spec.model
        ));
    }
    Ok(())
}

pub(crate) fn plan(pg: &Pg, model: &str, direction: LayoutDirection) -> Result<LayoutPlan> {
    let (spec, _module, typed) = pg.layout_of(model)?;
    let revert = direction == LayoutDirection::Revert;
    match (revert, typed) {
        (false, true) => {
            return Err(format!(
                "{model} is in its own table already: nothing to apply (revert is the way back)"
            ));
        }
        (true, false) => {
            return Err(format!(
                "{model} is stored as documents: nothing to revert (apply converts it)"
            ));
        }
        _ => {}
    }
    let mut plan = LayoutPlan {
        model: model.to_string(),
        revert,
        column_digest: spec.digest(),
        ..LayoutPlan::default()
    };
    if revert {
        pg.main.read(Class::Aggregate, |c| {
            plan.records = c
                .query_one(&format!("SELECT count(*) FROM {}", q(&spec.model)), &[])?
                .get::<_, i64>(0) as u64;
            plan.bytes = c
                .query_one(
                    "SELECT pg_total_relation_size($1::text::regclass)",
                    &[&q(&spec.model)],
                )?
                .get::<_, i64>(0)
                .max(0) as u64;
            environment(c, &spec, &mut plan)
        })?;
        // The table is there, so a relation of that name is not "in the way" on the way back.
        plan.environment
            .retain(|m| !m.contains("a relation of that name already exists"));
    } else {
        let mut found = Found::default();
        let mut gen_diffs: Vec<LayoutFinding> = Vec::new();
        pg.main
            .read(Class::List, |c| environment(c, &spec, &mut plan))?;
        let mut records = 0u64;
        let mut bytes = 0u64;
        pg.main.snapshot(Class::Aggregate, |tx| {
            let mut after = 0i64;
            loop {
                let rows = tx.query(
                    "SELECT seq, id, data, pg_column_size(data)::bigint FROM obop_record \
                     WHERE model = $1 AND seq > $2 ORDER BY seq LIMIT $3",
                    &[&spec.model, &after, &COPY_BATCH],
                )?;
                let Some(last) = rows.last() else { break };
                after = last.get::<_, i64>(0);
                for r in &rows {
                    let doc = crate::pg::pg_fields(r.get::<_, J>(2))?;
                    prepare(&spec, r.get(0), &r.get::<_, String>(1), &doc, &mut found);
                    records += 1;
                    bytes += r.get::<_, i64>(3).max(0) as u64 + 40;
                }
            }
            Ok(())
        })?;
        plan.records = records;
        plan.bytes = bytes;
        // The generated fields are the database's to compute: a copy that is rolled back says
        // what it would compute. It needs the rights of the conversion (a table to make).
        let has_generated = spec.fields.iter().any(|f| f.generated.is_some());
        if has_generated && plan.environment.is_empty() && !found.any() {
            let spec2 = spec.clone();
            let outcome = pg.main.tx_decide(Class::Batch, true, |c| {
                let copy = copy_rows(c, &spec2, "rehearsal", true, &mut gen_diffs)?;
                let _ = copy;
                Ok(((), false))
            });
            if let Err(why) = outcome {
                plan.environment.push(format!(
                    "{}: the generated fields could not be compared in a copy that is rolled back: {why}",
                    spec.model
                ));
            }
        }
        plan.refused = found.refused;
        plan.other_form = found.other_form;
        plan.generated_differs = gen_diffs;
        plan.null_keys = found.null_keys;
        plan.listed_more = found.more;
    }
    plan.plan_id = plan_id(model, direction, &plan.column_digest, plan.records);
    Ok(plan)
}

// ---- the swap -----------------------------------------------------------------------------------------------

/// Make the table and copy every record of the model into it. With `rehearse`, the table and its
/// types are made in the caller's transaction too (the caller rolls back) and the generated
/// differences are collected instead of refusing. Returns the number of records.
fn copy_rows(
    c: &mut Client,
    spec: &TypedSpec,
    module: &str,
    rehearse: bool,
    gen_diffs: &mut Vec<LayoutFinding>,
) -> PR<u64> {
    let present = relation_present(c, "obop_layout")?;
    crate::pg_typed::make_table(c, spec, module, present)?;
    let sql = insert_sql(spec);
    let has_generated = spec.fields.iter().any(|f| f.generated.is_some());
    let mut after = 0i64;
    let mut copied = 0u64;
    let mut found = Found::default();
    loop {
        let rows = c.query(
            "SELECT seq, id, data FROM obop_record WHERE model = $1 AND seq > $2 \
             ORDER BY seq LIMIT $3",
            &[&spec.model, &after, &COPY_BATCH],
        )?;
        let Some(last) = rows.last() else { break };
        after = last.get::<_, i64>(0);
        let mut batch: Vec<Prepared> = Vec::with_capacity(rows.len());
        let mut seqs: Vec<i64> = Vec::with_capacity(rows.len());
        for r in &rows {
            let doc = crate::pg::pg_fields(r.get::<_, J>(2)).map_err(PErr::Msg)?;
            let seq: i64 = r.get(0);
            batch.push(prepare(spec, seq, &r.get::<_, String>(1), &doc, &mut found));
            seqs.push(seq);
        }
        if found.any() {
            return Err(PErr::Msg(refusal(spec, &found)));
        }
        let objects: Vec<J> = batch.iter().map(|p| p.object.clone()).collect();
        let n = c.execute(&sql, &[&J::Array(objects)])?;
        if n as usize != batch.len() {
            return Err(PErr::Msg(format!(
                "{}: {} records were read and {n} were written",
                spec.model,
                batch.len()
            )));
        }
        copied += n;
        if has_generated {
            let mut diffs = Vec::new();
            compare_generated(c, spec, &batch, &seqs, &mut diffs)?;
            if !diffs.is_empty() {
                if rehearse {
                    gen_diffs.extend(diffs.into_iter().take(LAYOUT_LIST_MAX));
                } else {
                    let d = &diffs[0];
                    return Err(PErr::Msg(format!(
                        "{} {}: {} {}; the database computes it, so the conversion would change the document (run `obop storage layout plan {}`)",
                        spec.model, d.id, d.field, d.reason, spec.model
                    )));
                }
            }
        }
    }
    crate::pg_typed::reset_sequences(c, spec)?;
    Ok(copied)
}

fn refusal(spec: &TypedSpec, found: &Found) -> String {
    let first = found
        .refused
        .first()
        .or(found.other_form.first())
        .map(|f| format!("{} {}: {}", f.id, f.field, f.reason))
        .unwrap_or_default();
    format!(
        "{}: the conversion is refused while {} value(s) or key(s) and {} value(s) in another form are listed (first: {first}); nothing was changed. Run `obop storage layout plan {}` to see them all",
        spec.model, found.refused_n, found.other_n, spec.model
    )
}

/// `set_config` for this transaction.
fn set_local(c: &mut Client, name: &str, value: &str) -> PR<()> {
    c.query_one("SELECT set_config($1, $2, true)", &[&name, &value])?;
    Ok(())
}

/// Take the model's lock exclusively, waiting at most `wait`, and say when it was had.
fn lock_exclusive(c: &mut Client, model: &str, wait: Duration, what: &str) -> PR<Instant> {
    set_local(c, "statement_timeout", "0")?;
    set_local(c, "idle_in_transaction_session_timeout", "0")?;
    set_local(c, "lock_timeout", &format!("{}ms", wait.as_millis().max(1)))?;
    c.execute(
        "SELECT pg_advisory_xact_lock($1, $2)",
        &[&LAYOUT_LOCK_NAMESPACE, &model_key(model)],
    )
    .map_err(|err| {
        let m = e(err);
        if m.contains("lock timeout") {
            PErr::Msg(format!(
                "{model}: the writes of the model did not pause within {} s (a write that holds the model's lock has not finished); nothing was changed by the {what}",
                wait.as_secs()
            ))
        } else {
            PErr::Msg(m)
        }
    })?;
    set_local(c, "lock_timeout", "0")?;
    Ok(Instant::now())
}

fn write_ledger(c: &mut Client, opts: &SwapOptions) -> PR<()> {
    if let Some((model, id, fields)) = &opts.ledger {
        c.execute(
            "INSERT INTO obop_record (model, id, data) VALUES ($1, $2, $3)",
            &[model, id, &J::Object(fields.clone())],
        )?;
    }
    Ok(())
}

/// The SQL that counts the records of the model whose documents differ between the two places,
/// or are in one only. The document side drops its top-level JSON nulls, except those of a `json`
/// field, which a typed record keeps (OR-47); every other value is compared as `jsonb` compares it.
fn difference_sql(spec: &TypedSpec) -> String {
    let keep: Vec<String> = spec.null_keeping_fields().iter().map(|n| lit(n)).collect();
    let keep_sql = if keep.is_empty() {
        String::new()
    } else {
        format!(" OR x.key IN ({})", keep.join(", "))
    };
    format!(
        "SELECT count(*) FROM \
         (SELECT o.id, o.seq, coalesce((SELECT jsonb_object_agg(x.key, x.value) \
            FROM jsonb_each(o.data) x WHERE x.value <> 'null'::jsonb{keep_sql}), '{{}}'::jsonb) AS data \
          FROM obop_record o WHERE o.model = $1) o \
         FULL JOIN (SELECT t.\"id\"::text AS id, t.\"obop_seq\" AS seq, {} AS data FROM {} t) n \
           ON o.id = n.id \
         WHERE o.id IS NULL OR n.id IS NULL OR o.seq <> n.seq OR o.data <> n.data",
        doc_expr(spec, "t"),
        q(&spec.model)
    )
}

pub(crate) fn apply(pg: &Pg, model: &str, opts: &SwapOptions) -> Result<SwapDone> {
    let (spec, module, typed) = pg.layout_of(model)?;
    if typed {
        return Err(format!("{model} is in its own table already"));
    }
    let started = Instant::now();
    let spec_tx = spec.clone();
    let done = pg.main.tx_decide(Class::Batch, true, |c| {
        crate::schema::take_lock(c)?;
        let locked = lock_exclusive(c, model, opts.lock_wait, "conversion")?;
        // The truth, now that nothing can move under us.
        let present = relation_present(c, "obop_layout")?;
        let listed = present
            && c.query_opt("SELECT 1 FROM obop_layout WHERE model = $1", &[&model])?
                .is_some();
        let taken = relation_present(c, model)?;
        if listed || taken {
            return Err(PErr::Msg(format!(
                "{model}: a table of that name exists already; another process converted it, or a relation of that name is in the way"
            )));
        }
        let mut unused = Vec::new();
        let n = copy_rows(c, &spec_tx, &module, false, &mut unused)?;
        // Stop when the two places differ.
        let differ: i64 = c
            .query_one(&difference_sql(&spec_tx), &[&model])?
            .get(0);
        if differ != 0 {
            return Err(PErr::Msg(format!(
                "{model}: {differ} record(s) differ between the documents and the table as documents; the swap was stopped and nothing was changed"
            )));
        }
        let deleted = c.execute("DELETE FROM obop_record WHERE model = $1", &[&model])?;
        if deleted != n {
            return Err(PErr::Msg(format!(
                "{model}: {n} records were copied and {deleted} document rows were removed (a write reached the old place); nothing was changed"
            )));
        }
        write_ledger(c, opts)?;
        let held = locked.elapsed();
        Ok(((n, held), true))
    });
    let (records, held) = done?;
    pg.typed.set((*spec).clone());
    pg.typed.note_module(model, &module);
    Ok(SwapDone {
        model: model.to_string(),
        revert: false,
        records,
        held_ms: held.as_millis() as u64,
        total_ms: started.elapsed().as_millis() as u64,
    })
}

pub(crate) fn revert(pg: &Pg, model: &str, opts: &SwapOptions) -> Result<SwapDone> {
    let (spec, module, typed) = pg.layout_of(model)?;
    if !typed {
        return Err(format!("{model} is stored as documents already"));
    }
    let started = Instant::now();
    let spec_tx = spec.clone();
    let done = pg.main.tx_decide(Class::Batch, true, |c| {
        crate::schema::take_lock(c)?;
        let locked = lock_exclusive(c, model, opts.lock_wait, "reversion")?;
        let sha: Option<String> = c
            .query_opt("SELECT sha256 FROM obop_layout WHERE model = $1", &[&model])?
            .map(|r| r.get(0));
        match sha {
            Some(d) if d == spec_tx.digest() => {}
            Some(_) => {
                return Err(PErr::Msg(format!(
                    "{model}: layout_drift: the typed table was made from another declaration"
                )));
            }
            None => {
                return Err(PErr::Msg(format!(
                    "{model}: the catalogue does not list a typed table (another process reverted it)"
                )));
            }
        }
        let stray: i64 = c
            .query_one("SELECT count(*) FROM obop_record WHERE model = $1", &[&model])?
            .get(0);
        if stray > 0 {
            return Err(PErr::Msg(format!(
                "{model}: {stray} document rows of this model exist beside its table (layout_stray_rows); nothing was changed"
            )));
        }
        // A view that reads the table (a module's read of its own model, D99 Decision 18) would
        // stop the drop at the end: say so before anything is copied.
        let readers: Vec<String> = c
            .query(
                "SELECT DISTINCT vn.nspname::text || '.' || v.relname::text \
                   FROM pg_rewrite r \
                   JOIN pg_class v ON v.oid = r.ev_class \
                   JOIN pg_namespace vn ON vn.oid = v.relnamespace \
                   JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                                   AND d.refclassid = 'pg_class'::regclass \
                  WHERE d.refobjid = $1::text::regclass AND v.oid <> d.refobjid ORDER BY 1",
                &[&q(model)],
            )?
            .iter()
            .map(|r| r.get(0))
            .collect();
        if !readers.is_empty() {
            return Err(PErr::Msg(format!(
                "{model}: the table is read by {} (a module's SQL reads it, D99 Decision 18, or a view of the operator's); the way back would drop the table: take the read out of the module and run `obop migrate run`, or drop the view, and run it again; nothing was changed",
                readers.join(", ")
            )));
        }
        let have: i64 = c
            .query_one(&format!("SELECT count(*) FROM {}", q(model)), &[])?
            .get(0);
        let sql = format!(
            "INSERT INTO obop_record (seq, model, id, data) OVERRIDING SYSTEM VALUE \
             SELECT t.\"obop_seq\", $1::text, t.\"id\"::text, {} FROM {} t ORDER BY t.\"obop_seq\"",
            doc_expr(&spec_tx, "t"),
            q(model)
        );
        let n = c.execute(&sql, &[&model])?;
        if n as i64 != have {
            return Err(PErr::Msg(format!(
                "{model}: {have} records are in the table and {n} were copied back; nothing was changed"
            )));
        }
        c.batch_execute(&format!("DROP TABLE {}", q(model)))?;
        // The enum types that no other table uses go with it.
        for en in &spec_tx.enums {
            let uses: i64 = c
                .query_one(
                    "SELECT count(*) FROM pg_attribute a JOIN pg_type ty ON ty.oid = a.atttypid \
                     JOIN pg_class cl ON cl.oid = a.attrelid \
                     WHERE ty.typname = $1::text AND NOT a.attisdropped AND a.attnum > 0 \
                       AND cl.relkind IN ('r', 'p') \
                       AND ty.typnamespace = current_schema()::regnamespace",
                    &[&en.name],
                )?
                .get(0);
            if uses == 0 {
                c.batch_execute(&format!("DROP TYPE {}", q(&en.name)))?;
            }
        }
        c.execute("DELETE FROM obop_layout WHERE model = $1", &[&model])?;
        write_ledger(c, opts)?;
        let held = locked.elapsed();
        Ok(((n, held), true))
    });
    let (records, held) = done?;
    pg.typed.set_pending(spec, &module);
    Ok(SwapDone {
        model: model.to_string(),
        revert: true,
        records,
        held_ms: held.as_millis() as u64,
        total_ms: started.elapsed().as_millis() as u64,
    })
}
