//! The definition of an index of the record table (D78): what it covers, its name and the text of
//! its `CREATE INDEX`. Registry-free and pure: `obop-commands` lowers a model's declared and
//! automatic indexes to [`IndexSpec`]s, `pg_index.rs` builds them.
//!
//! * Every expression comes from [`crate::keyexpr`] (the one writer of expression text), so an
//!   index and the query that should use it match by text.
//! * The name is `obop_ix_{model[..20]}_{hex(sha256(canonical))[..16]}` (45 characters at most),
//!   `obop_ix_sys_{hash}` for the system index. The canonical text begins with
//!   `v{EXPR_VERSION}`, so any change of expression, direction, predicate or version is a new
//!   name, and the old index shows as an orphan instead of being silently kept.
//! * Model and field names are inlined as validated identifiers and `where` values as quoted
//!   literals that match `^[A-Za-z0-9 _.@:+-]{0,64}$`; nothing else reaches the DDL.

use crate::keyexpr::{self, EXPR_VERSION, Slot};
use crate::{Result, ident};
use sha2::{Digest, Sha256};

/// What an index is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecKind {
    /// `(model, expr..., id)` btree, or a partial one when there is a filter.
    Btree,
    /// A trigram GIN index over the lower-cased text of one field, partial on the model.
    Trigram,
    /// A GIN index over the member tokens of a `shared_with` field, partial on the model.
    Members,
}

impl SpecKind {
    pub fn name(self) -> &'static str {
        match self {
            SpecKind::Btree => "btree",
            SpecKind::Trigram => "trigram",
            SpecKind::Members => "members",
        }
    }
}

/// One column: a field read as `slot`, ascending or descending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecCol {
    pub field: String,
    pub slot: Slot,
    pub desc: bool,
}

/// A literal of a condition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpecLit {
    Text(String),
    Int(i64),
    Bool(bool),
}

/// The comparison of a condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecOp {
    Eq,
    Ne,
    In,
    /// `true`: the field is empty; `false`: it is not.
    IsNull(bool),
}

/// One condition of a partial index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecCond {
    pub field: String,
    pub slot: Slot,
    pub op: SpecOp,
    pub values: Vec<SpecLit>,
}

/// An index of `obop_record`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexSpec {
    /// The model, or `None` for the system index of the whole table.
    pub model: Option<String>,
    pub kind: SpecKind,
    pub cols: Vec<SpecCol>,
    pub filter: Vec<SpecCond>,
}

/// The longest model prefix of a name.
const NAME_MODEL_CHARS: usize = 20;

fn lit_ok(s: &str) -> bool {
    s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _.@:+-".contains(&b))
}

impl IndexSpec {
    /// The system index `(model, (id COLLATE "C"))` of the whole table.
    pub fn system() -> Self {
        IndexSpec {
            model: None,
            kind: SpecKind::Btree,
            cols: Vec::new(),
            filter: Vec::new(),
        }
    }

    /// A refusal of a spec that could not be written safely or could not be built.
    pub fn validate(&self) -> Result<()> {
        if let Some(m) = &self.model {
            ident(m)?;
        } else if !self.cols.is_empty() || !self.filter.is_empty() || self.kind != SpecKind::Btree {
            return Err("the system index has no columns and no condition".into());
        }
        let n = self.cols.len();
        match self.kind {
            SpecKind::Btree => {
                if self.model.is_some() && !(1..=4).contains(&n) {
                    return Err("a btree index has one to four columns".into());
                }
            }
            SpecKind::Trigram | SpecKind::Members => {
                if n != 1 || !self.filter.is_empty() || self.model.is_none() {
                    return Err(
                        "a trigram or members index is on one field of a model, with no condition"
                            .into(),
                    );
                }
            }
        }
        for c in &self.cols {
            ident(&c.field)?;
            let slot_ok = match self.kind {
                SpecKind::Btree => matches!(
                    c.slot,
                    Slot::Str | Slot::Int | Slot::Bool | Slot::Date | Slot::Instant | Slot::Dec
                ),
                SpecKind::Trigram => c.slot == Slot::Lower && !c.desc,
                SpecKind::Members => c.slot == Slot::Members && !c.desc,
            };
            if !slot_ok {
                return Err(format!(
                    "the column {} cannot be read as {} in a {} index",
                    c.field,
                    c.slot.name(),
                    self.kind.name()
                ));
            }
        }
        if self.filter.len() > 3 {
            return Err("a partial index has at most three conditions".into());
        }
        for c in &self.filter {
            ident(&c.field)?;
            if !matches!(
                c.slot,
                Slot::Str | Slot::Int | Slot::Bool | Slot::Date | Slot::Instant
            ) {
                return Err(format!(
                    "a condition cannot read {} as {}",
                    c.field,
                    c.slot.name()
                ));
            }
            let want = match c.op {
                SpecOp::Eq | SpecOp::Ne => 1..=1,
                SpecOp::In => 1..=10,
                SpecOp::IsNull(_) => 0..=0,
            };
            if !want.contains(&c.values.len()) {
                return Err(format!(
                    "the condition on {} has the wrong number of values",
                    c.field
                ));
            }
            for v in &c.values {
                let fits = match (c.slot, v) {
                    (Slot::Str | Slot::Date | Slot::Instant, SpecLit::Text(t)) => lit_ok(t),
                    (Slot::Int, SpecLit::Int(_)) => true,
                    (Slot::Bool, SpecLit::Bool(_)) => true,
                    _ => false,
                };
                if !fits {
                    return Err(format!(
                        "a value of the condition on {} is not valid",
                        c.field
                    ));
                }
            }
        }
        Ok(())
    }

    /// The text the name is the hash of: begins with `v{EXPR_VERSION}` and holds every part of
    /// the definition.
    pub fn canonical(&self) -> String {
        let mut s = format!(
            "v{EXPR_VERSION}|{}|{}|",
            self.model.as_deref().unwrap_or("*"),
            self.kind.name()
        );
        let cols: Vec<String> = self
            .cols
            .iter()
            .map(|c| {
                format!(
                    "{}:{}:{}",
                    c.field,
                    c.slot.name(),
                    if c.desc { "d" } else { "a" }
                )
            })
            .collect();
        s.push_str(&cols.join(","));
        s.push('|');
        let conds: Vec<String> = self
            .filter
            .iter()
            .map(|c| {
                let op = match c.op {
                    SpecOp::Eq => "eq".to_string(),
                    SpecOp::Ne => "ne".to_string(),
                    SpecOp::In => "in".to_string(),
                    SpecOp::IsNull(true) => "null".to_string(),
                    SpecOp::IsNull(false) => "notnull".to_string(),
                };
                let vals: Vec<String> = c
                    .values
                    .iter()
                    .map(|v| match v {
                        SpecLit::Text(t) => format!("t={t}"),
                        SpecLit::Int(i) => format!("i={i}"),
                        SpecLit::Bool(b) => format!("b={b}"),
                    })
                    .collect();
                format!("{}:{}:{}:{}", c.field, c.slot.name(), op, vals.join(";"))
            })
            .collect();
        s.push_str(&conds.join(","));
        s
    }

    /// `obop_ix_{model[..20]}_{16 hex}`, or `obop_ix_sys_{16 hex}`.
    pub fn name(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.canonical().as_bytes());
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let hex = &hex[..16];
        match &self.model {
            None => format!("obop_ix_sys_{hex}"),
            Some(m) => {
                let cut: String = m.chars().take(NAME_MODEL_CHARS).collect();
                format!("obop_ix_{cut}_{hex}")
            }
        }
    }

    fn column_sql(c: &SpecCol) -> Result<String> {
        let e = keyexpr::field_expr(c.slot, &c.field, None)?;
        Ok(if c.desc { format!("{e} DESC") } else { e })
    }

    fn lit_sql(v: &SpecLit) -> String {
        match v {
            SpecLit::Text(t) => format!("'{}'", t.replace('\'', "''")),
            SpecLit::Int(i) => i.to_string(),
            SpecLit::Bool(b) => b.to_string(),
        }
    }

    fn condition_sql(c: &SpecCond) -> Result<String> {
        let e = keyexpr::field_expr(c.slot, &c.field, None)?;
        let one = || Self::lit_sql(&c.values[0]);
        Ok(match c.op {
            SpecOp::Eq => format!("{e} = {}", one()),
            SpecOp::Ne => format!("{e} <> {}", one()),
            SpecOp::In => format!(
                "{e} IN ({})",
                c.values
                    .iter()
                    .map(Self::lit_sql)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            SpecOp::IsNull(true) => format!("{e} IS NULL"),
            SpecOp::IsNull(false) => format!("{e} IS NOT NULL"),
        })
    }

    /// The statement that builds the index, `CREATE INDEX CONCURRENTLY IF NOT EXISTS`.
    pub fn create_sql(&self) -> Result<String> {
        self.validate()?;
        let name = self.name();
        let id = keyexpr::id_expr(None)?;
        let head = format!("CREATE INDEX CONCURRENTLY IF NOT EXISTS {name} ON obop_record");
        let Some(model) = self.model.as_deref() else {
            return Ok(format!("{head} (model, {id})"));
        };
        Ok(match self.kind {
            SpecKind::Btree if self.filter.is_empty() => {
                let mut cols = vec!["model".to_string()];
                for c in &self.cols {
                    cols.push(Self::column_sql(c)?);
                }
                cols.push(id);
                format!("{head} ({})", cols.join(", "))
            }
            SpecKind::Btree => {
                let mut cols = Vec::new();
                for c in &self.cols {
                    cols.push(Self::column_sql(c)?);
                }
                cols.push(id);
                let mut preds = vec![format!("model = '{model}'")];
                for c in &self.filter {
                    preds.push(Self::condition_sql(c)?);
                }
                format!("{head} ({}) WHERE {}", cols.join(", "), preds.join(" AND "))
            }
            SpecKind::Trigram => format!(
                "{head} USING gin ({} gin_trgm_ops) WHERE model = '{model}'",
                Self::column_sql(&self.cols[0])?
            ),
            SpecKind::Members => format!(
                "{head} USING gin ({}) WHERE model = '{model}'",
                Self::column_sql(&self.cols[0])?
            ),
        })
    }

    /// A short description for a message: `orders (customer_id)`.
    pub fn describe(&self) -> String {
        let cols: Vec<String> = self
            .cols
            .iter()
            .map(|c| format!("{}{}", if c.desc { "-" } else { "" }, c.field))
            .collect();
        format!(
            "{} ({})",
            self.model.as_deref().unwrap_or("all models"),
            cols.join(", ")
        )
    }
}

/// `DROP INDEX CONCURRENTLY IF EXISTS name`, for a name this module makes.
pub fn drop_sql(name: &str) -> Result<String> {
    if !managed_name(name) {
        return Err(format!("{name:?} is not an index name that obop makes"));
    }
    Ok(format!("DROP INDEX CONCURRENTLY IF EXISTS {name}"))
}

/// An index name of the form [`IndexSpec::name`] makes: `obop_ix_` and identifier characters.
pub fn managed_name(n: &str) -> bool {
    n.starts_with("obop_ix_") && ident(n).is_ok()
}

/// One index of `obop_record` as the catalogue has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexFound {
    pub name: String,
    /// `indisvalid`: the planner may use it.
    pub valid: bool,
    /// A build of it is running right now (`pg_stat_progress_create_index`).
    pub building: bool,
    /// Scans since the statistics were reset.
    pub scans: i64,
    pub size_bytes: i64,
    /// `pg_get_indexdef`: definition text, for a report; not for a decision.
    pub definition: String,
}

/// What a request to build or drop an index came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexOutcome {
    /// The index was made and is valid.
    Built,
    /// The index was there and valid; nothing was done.
    AlreadyValid,
    /// The index was dropped.
    Dropped,
    /// The role may not use the owner of the record table: nothing was attempted. The operator
    /// runs the same command with the owner's address.
    NeedsOwner,
    /// A pooler in transaction mode and no direct address: nothing was attempted.
    NeedsDirect,
    /// Another process holds the index lock or is building this very index; try again later.
    Busy,
    /// The store has no such index, or the server lacks what it needs (`pg_trgm`, ICU).
    Unsupported(String),
}

/// Where a wanted index comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Declared in a manifest.
    Declared,
    /// Made by the platform for refs, row rules, governed fields and the like.
    Automatic,
    /// The index of the whole table.
    System,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Origin::Declared => "declared",
            Origin::Automatic => "automatic",
            Origin::System => "system",
        }
    }
}

/// An index the registry wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesiredIndex {
    pub spec: IndexSpec,
    pub origin: Origin,
    /// A ref, `access.own` or unique index: a prune never offers it, and the report says so.
    pub protected: bool,
}

/// How a wanted index stands in the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Valid,
    Invalid,
    Building,
    Missing,
}

impl Health {
    pub fn name(self) -> &'static str {
        match self {
            Health::Valid => "valid",
            Health::Invalid => "invalid",
            Health::Building => "building",
            Health::Missing => "missing",
        }
    }
}

/// One wanted index with its state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexRow {
    pub name: String,
    pub model: String,
    pub kind: SpecKind,
    pub origin: Origin,
    pub protected: bool,
    pub health: Health,
    pub scans: i64,
    pub size_bytes: i64,
}

/// What `obop storage indexes` reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexReport {
    pub rows: Vec<IndexRow>,
    /// `obop_ix_` indexes that no registered model wants any more: reported, dropped only by
    /// the prune.
    pub orphans: Vec<IndexFound>,
    /// Indexes on the records table that obop did not make and does not know.
    pub unmanaged: Vec<IndexFound>,
}

/// Indexes of the record store that are not this module's and not unmanaged.
const KNOWN_BASE: [&str; 3] = ["obop_record_pkey", "obop_record_seq", "obop_record_seq_all"];

impl IndexReport {
    pub fn count(&self, origin: Origin) -> usize {
        self.rows.iter().filter(|r| r.origin == origin).count()
    }
    pub fn health(&self, h: Health) -> usize {
        self.rows.iter().filter(|r| r.health == h).count()
    }
}

/// Lay the wanted indexes beside what the database holds. The wanted ones are deduplicated by
/// name (a declared index equal to an automatic one is one index, shown as the automatic one).
pub fn classify(desired: &[DesiredIndex], found: &[IndexFound]) -> IndexReport {
    let mut rep = IndexReport::default();
    let mut names: Vec<String> = Vec::new();
    for d in desired {
        let name = d.spec.name();
        if names.contains(&name) {
            continue;
        }
        let f = found.iter().find(|f| f.name == name);
        rep.rows.push(IndexRow {
            model: d.spec.model.clone().unwrap_or_default(),
            kind: d.spec.kind,
            origin: d.origin,
            protected: d.protected,
            health: match f {
                None => Health::Missing,
                Some(f) if f.valid => Health::Valid,
                Some(f) if f.building => Health::Building,
                Some(_) => Health::Invalid,
            },
            scans: f.map_or(0, |f| f.scans),
            size_bytes: f.map_or(0, |f| f.size_bytes),
            name: name.clone(),
        });
        names.push(name);
    }
    for f in found {
        if names.contains(&f.name) {
            continue;
        }
        if managed_name(&f.name) {
            rep.orphans.push(f.clone());
        } else if !f.name.starts_with("obop_uq_") && !KNOWN_BASE.contains(&f.name.as_str()) {
            rep.unmanaged.push(f.clone());
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(f: &str, slot: Slot, desc: bool) -> SpecCol {
        SpecCol {
            field: f.into(),
            slot,
            desc,
        }
    }

    fn orders() -> IndexSpec {
        IndexSpec {
            model: Some("orders".into()),
            kind: SpecKind::Btree,
            cols: vec![
                col("customer_id", Slot::Str, false),
                col("total", Slot::Int, true),
            ],
            filter: vec![],
        }
    }

    #[test]
    fn index_name_is_definition_hashed_and_45_chars() {
        let n = orders().name();
        assert!(n.starts_with("obop_ix_orders_"), "{n}");
        assert_eq!(n.len(), "obop_ix_orders_".len() + 16);
        let long = IndexSpec {
            model: Some("a".repeat(64)),
            ..orders()
        };
        assert_eq!(long.name().len(), 45);
        assert!(IndexSpec::system().name().starts_with("obop_ix_sys_"));
        assert_eq!(IndexSpec::system().name().len(), "obop_ix_sys_".len() + 16);
        // The same definition, the same name; every name is a valid identifier.
        assert_eq!(orders().name(), orders().name());
        assert!(ident(&long.name()).is_ok());
        assert!(managed_name(&n) && !managed_name("obop_uq_x") && !managed_name("obop_ix_a;b"));
        assert!(
            orders()
                .canonical()
                .starts_with(&format!("v{EXPR_VERSION}|"))
        );
    }

    #[test]
    fn canonical_changes_with_every_part() {
        let base = orders();
        let mut seen = vec![base.name()];
        let mut variants: Vec<IndexSpec> = Vec::new();
        let mut v = base.clone();
        v.model = Some("orders2".into());
        variants.push(v);
        let mut v = base.clone();
        v.kind = SpecKind::Trigram;
        variants.push(v);
        let mut v = base.clone();
        v.cols[0].field = "other".into();
        variants.push(v);
        let mut v = base.clone();
        v.cols[0].slot = Slot::Raw;
        variants.push(v);
        let mut v = base.clone();
        v.cols[1].desc = false;
        variants.push(v);
        let mut v = base.clone();
        v.cols.reverse();
        variants.push(v);
        let mut v = base.clone();
        v.cols.pop();
        variants.push(v);
        for filter in [
            vec![SpecCond {
                field: "state".into(),
                slot: Slot::Str,
                op: SpecOp::Eq,
                values: vec![SpecLit::Text("open".into())],
            }],
            vec![SpecCond {
                field: "state".into(),
                slot: Slot::Str,
                op: SpecOp::Ne,
                values: vec![SpecLit::Text("open".into())],
            }],
            vec![SpecCond {
                field: "state".into(),
                slot: Slot::Str,
                op: SpecOp::Eq,
                values: vec![SpecLit::Text("done".into())],
            }],
            vec![SpecCond {
                field: "state".into(),
                slot: Slot::Str,
                op: SpecOp::IsNull(true),
                values: vec![],
            }],
            vec![SpecCond {
                field: "state".into(),
                slot: Slot::Str,
                op: SpecOp::IsNull(false),
                values: vec![],
            }],
        ] {
            let mut v = base.clone();
            v.filter = filter;
            variants.push(v);
        }
        for v in variants {
            let n = v.name();
            assert!(
                !seen.contains(&n),
                "{} gave a name that was already used",
                v.canonical()
            );
            seen.push(n);
        }
        // The version is part of it: the text starts with it.
        assert!(base.canonical().starts_with("v2|") || EXPR_VERSION != 2);
    }

    #[test]
    fn create_sql_golden() {
        let id = "(id COLLATE \"C\")";
        // Plain composite: model first, the id last, a descending column as DESC.
        let plain = orders().create_sql().unwrap();
        let name = orders().name();
        let str_expr = keyexpr::field_expr(Slot::Str, "customer_id", None).unwrap();
        let int_expr = keyexpr::field_expr(Slot::Int, "total", None).unwrap();
        assert_eq!(
            plain,
            format!(
                "CREATE INDEX CONCURRENTLY IF NOT EXISTS {name} ON obop_record (model, {str_expr}, {int_expr} DESC, {id})"
            )
        );
        // The text of the columns is the one writer's, pinned here as well.
        assert_eq!(
            str_expr,
            "((CASE WHEN jsonb_typeof((data -> 'customer_id')) = 'string' THEN (data ->> 'customer_id') END) COLLATE \"C\")"
        );
        // The system index.
        assert_eq!(
            IndexSpec::system().create_sql().unwrap(),
            format!(
                "CREATE INDEX CONCURRENTLY IF NOT EXISTS {} ON obop_record (model, {id})",
                IndexSpec::system().name()
            )
        );
        // A partial index: the predicate names the model and the conditions, with quoted values.
        let partial = IndexSpec {
            filter: vec![
                SpecCond {
                    field: "state".into(),
                    slot: Slot::Str,
                    op: SpecOp::In,
                    values: vec![SpecLit::Text("a b".into()), SpecLit::Text("c".into())],
                },
                SpecCond {
                    field: "archived".into(),
                    slot: Slot::Bool,
                    op: SpecOp::Eq,
                    values: vec![SpecLit::Bool(false)],
                },
                SpecCond {
                    field: "qty".into(),
                    slot: Slot::Int,
                    op: SpecOp::Ne,
                    values: vec![SpecLit::Int(-3)],
                },
            ],
            ..orders()
        };
        let sql = partial.create_sql().unwrap();
        let pname = partial.name();
        assert!(sql.starts_with(&format!(
            "CREATE INDEX CONCURRENTLY IF NOT EXISTS {pname} ON obop_record ({str_expr}, {int_expr} DESC, {id}) WHERE model = 'orders' AND "
        )), "{sql}");
        assert!(
            sql.contains(" IN ('a b', 'c')") && sql.contains(" = false") && sql.contains(" <> -3"),
            "{sql}"
        );
        // Members and trigram: GIN, partial on the model.
        let members = IndexSpec {
            model: Some("doc".into()),
            kind: SpecKind::Members,
            cols: vec![col("shared", Slot::Members, false)],
            filter: vec![],
        };
        let m = members.create_sql().unwrap();
        assert!(
            m.contains(" USING gin (array_remove(regexp_split_to_array(")
                && m.ends_with("WHERE model = 'doc'"),
            "{m}"
        );
        let tri = IndexSpec {
            kind: SpecKind::Trigram,
            cols: vec![col("title", Slot::Lower, false)],
            ..members.clone()
        };
        let t = tri.create_sql().unwrap();
        assert!(
            t.contains("USING gin (lower(") && t.contains(" gin_trgm_ops) WHERE model = 'doc'"),
            "{t}"
        );
        // Dropping.
        assert_eq!(
            drop_sql(&name).unwrap(),
            format!("DROP INDEX CONCURRENTLY IF EXISTS {name}")
        );
        assert!(
            drop_sql("obop_record_pkey").is_err() && drop_sql("obop_ix_x; DROP TABLE y").is_err()
        );
    }

    #[test]
    fn a_spec_that_could_inject_or_cannot_be_built_is_refused() {
        let mut s = orders();
        s.model = Some("a'b".into());
        assert!(s.create_sql().is_err());
        let mut s = orders();
        s.cols[0].field = "x') OR (1=1".into();
        assert!(s.create_sql().is_err());
        let mut s = orders();
        s.filter = vec![SpecCond {
            field: "state".into(),
            slot: Slot::Str,
            op: SpecOp::Eq,
            values: vec![SpecLit::Text("x' OR 'a'='a".into())],
        }];
        assert!(s.create_sql().is_err());
        let mut s = orders();
        s.cols = vec![];
        assert!(s.create_sql().is_err());
        let mut s = orders();
        s.cols = (0..5)
            .map(|i| col(&format!("f{i}"), Slot::Str, false))
            .collect();
        assert!(s.create_sql().is_err());
        let mut s = orders();
        s.cols[0].slot = Slot::Lower;
        assert!(s.create_sql().is_err());
    }
}
