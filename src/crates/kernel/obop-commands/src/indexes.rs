//! The indexes the registry wants (D78): every model's declared and automatic indexes, lowered
//! to `obop_storage::IndexSpec`s (the registry-free definition that `obop-storage` hashes and
//! builds), and the system index of the whole table.
//!
//! `desired` is pure. Building them is `obop-ops` (the reconcile pass) and the CLI; this module
//! only says what should exist. Nothing here touches a database.

use obop_registry::{
    CondOp, FieldDef, FieldKind, IndexCond, IndexDef, IndexKind, Lit, ModelDef, index,
};
use obop_storage::keyexpr::Slot;
use obop_storage::{DesiredIndex, IndexSpec, Origin, SpecCol, SpecCond, SpecKind, SpecLit, SpecOp};

/// How a field of this kind is read in an index: the same slot the query pushdown reads it as,
/// so that an index and a query match by text.
pub fn slot_of(kind: &FieldKind) -> Slot {
    match kind {
        FieldKind::Number | FieldKind::Money => Slot::Int,
        FieldKind::Bool => Slot::Bool,
        FieldKind::Date => Slot::Date,
        FieldKind::Datetime => Slot::Instant,
        FieldKind::Decimal { .. } | FieldKind::Numeric => Slot::Dec,
        _ => Slot::Str,
    }
}

fn kind_of<'a>(m: &'a ModelDef, field: &str) -> Option<&'a FieldKind> {
    m.fields.iter().find(|f| f.name == field).map(|f| &f.kind)
}

fn lit_of(l: &Lit) -> Option<SpecLit> {
    Some(match l {
        Lit::Text(t) => SpecLit::Text(t.clone()),
        Lit::Int(i) => SpecLit::Int(*i),
        Lit::Bool(b) => SpecLit::Bool(*b),
        Lit::Null => return None,
    })
}

fn cond_of(m: &ModelDef, c: &IndexCond) -> Option<SpecCond> {
    let slot = slot_of(kind_of(m, c.field)?);
    let values = c.values.iter().map(lit_of).collect::<Option<Vec<_>>>()?;
    Some(SpecCond {
        field: c.field.to_string(),
        slot,
        op: match c.op {
            CondOp::Eq => SpecOp::Eq,
            CondOp::Ne => SpecOp::Ne,
            CondOp::In => SpecOp::In,
            CondOp::IsNull(b) => SpecOp::IsNull(b),
        },
        values,
    })
}

/// The spec of one index of `m`; `None` when it names something that is not there (a gate
/// problem, never built).
pub fn spec_of(m: &ModelDef, d: &IndexDef) -> Option<IndexSpec> {
    let (kind, slot_for): (SpecKind, fn(&FieldKind) -> Slot) = match d.kind {
        IndexKind::Btree => (SpecKind::Btree, slot_of),
        IndexKind::Trigram => (SpecKind::Trigram, |_| Slot::Lower),
        IndexKind::Members => (SpecKind::Members, |_| Slot::Members),
    };
    let cols = d
        .cols
        .iter()
        .map(|(f, desc)| {
            Some(SpecCol {
                field: f.to_string(),
                slot: slot_for(kind_of(m, f)?),
                desc: *desc,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let filter = d
        .filter
        .iter()
        .map(|c| cond_of(m, c))
        .collect::<Option<Vec<_>>>()?;
    let spec = IndexSpec {
        model: Some(m.name.to_string()),
        kind,
        cols,
        filter,
    };
    spec.validate().ok()?;
    Some(spec)
}

/// Whether the index protects something that must stay fast for correctness' sake: a ref, a row
/// rule field (`own`, `via`, `shared_with`, `public_field`).
fn protected(m: &ModelDef, d: &IndexDef) -> bool {
    let a = m.access.as_ref();
    d.cols.iter().any(|(c, _)| {
        matches!(kind_of(m, c), Some(FieldKind::Ref(_)))
            || a.is_some_and(|a| [a.own, a.via, a.shared_with, a.public_field].contains(&Some(*c)))
    })
}

/// What the models want: for each, the automatic indexes, then the declared ones that are not
/// equal to an automatic one; and the system index once.
pub fn desired<'a>(models: impl IntoIterator<Item = &'a ModelDef>) -> Vec<DesiredIndex> {
    let mut out: Vec<DesiredIndex> = vec![DesiredIndex {
        spec: IndexSpec::system(),
        origin: Origin::System,
        protected: true,
    }];
    let mut models: Vec<&ModelDef> = models.into_iter().collect();
    models.sort_by_key(|m| m.name);
    for m in models {
        // The records of a typed model are in a table of its own, not in `obop_record` (D104): the
        // indexes of such a table are not built yet (Decision 8), and the document-layout
        // indexes would index nothing.
        if m.ext.typed.is_some() {
            continue;
        }
        for d in index::automatic(m) {
            if let Some(spec) = spec_of(m, &d) {
                out.push(DesiredIndex {
                    spec,
                    origin: Origin::Automatic,
                    protected: protected(m, &d),
                });
            }
        }
        for d in index::declared_effective(m) {
            if let Some(spec) = spec_of(m, d) {
                out.push(DesiredIndex {
                    spec,
                    origin: Origin::Declared,
                    protected: false,
                });
            }
        }
    }
    out
}

/// Whether a value written to `field` of `model` is held to 1,000 bytes (the field is an indexed
/// text field): used by `check_json`.
pub fn text_is_indexed(m: &ModelDef, field: &FieldDef) -> bool {
    index::is_text_indexed(m, field)
}
