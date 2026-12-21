//! Declared and automatic indexes of a model (D78): the caps, the gate and the list of the
//! indexes the platform makes for itself. Pure metadata; the DDL is written by `obop-storage`.
//!
//! An index is an [`IndexDef`] of `ModelDef.ext.indexes` (declared in the manifest) or one of
//! [`automatic`] (derived from the model). The stored boolean `public_field` index, the
//! `created_at` index and the system index of the whole table are part of that list or of the
//! storage side; the system index is not a model's and is made by `obop-commands`.

use crate::{
    CondOp, FieldDef, FieldKind, IndexCond, IndexDef, IndexKind, Lit, ModelDef, Module, Violation,
};

/// Declared indexes per model.
pub const MAX_DECLARED_PER_MODEL: usize = 12;
/// Declared indexes per package.
pub const MAX_DECLARED_PER_PACKAGE: usize = 60;
/// Declared and automatic indexes per model together.
pub const MAX_PER_MODEL: usize = 24;
/// Columns of one btree index (the id is appended and not counted).
pub const MAX_COLUMNS: usize = 4;
/// Conditions of a partial index.
pub const MAX_CONDITIONS: usize = 3;
/// Values of an `in` condition.
pub const MAX_IN_VALUES: usize = 10;
/// The most bytes a value of an indexed text field has: a btree row above 2,704 bytes makes an
/// INSERT fail, so the API refuses a longer value before it reaches the database.
pub const INDEXED_TEXT_MAX_BYTES: usize = 1_000;
/// The most bytes the text values of one index row have together. The same 2,704-byte limit
/// applies to the whole row of a composite index, and a row of three values of 1,000 bytes is
/// refused by PostgreSQL, so the API refuses a record whose values for one index add up to more
/// than this before it reaches the database. The rest of the row (the model name, the id, the
/// other columns) fits in the 704 bytes that remain.
pub const INDEXED_ROW_TEXT_MAX_BYTES: usize = 2_000;

/// Whether `s` is a text a `where` of an index may hold: `^[A-Za-z0-9 _.@:+-]{0,64}$`. This
/// grammar is the injection defence: nothing else is ever put in DDL as a literal.
pub fn where_value_ok(s: &str) -> bool {
    s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _.@:+-".contains(&b))
}

/// The indexes the platform makes for a model without being asked (D78 Decision 2): a btree for
/// every stored `ref` field, for `access.own` and for every governed field; the members index of
/// `access.shared_with`; the stored boolean `access.public_field`; `created_at` of a tracked
/// model. The system index of the whole table is not here.
pub fn automatic(m: &ModelDef) -> Vec<IndexDef> {
    let stored = |name: &str| {
        m.fields
            .iter()
            .find(|f| f.name == name)
            .filter(|f| f.computed.is_none())
    };
    let mut out: Vec<IndexDef> = Vec::new();
    let mut push = |kind: IndexKind, field: &'static str| {
        let d = IndexDef {
            cols: vec![(field, false)],
            kind,
            filter: Vec::new(),
        };
        if !out.contains(&d) {
            out.push(d);
        }
    };
    for f in &m.fields {
        if f.computed.is_none() && matches!(f.kind, FieldKind::Ref(_)) {
            push(IndexKind::Btree, f.name);
        }
    }
    if let Some(a) = &m.access {
        if let Some(f) = a.own.and_then(stored) {
            push(IndexKind::Btree, f.name);
        }
        if let Some(f) = a.via.and_then(stored) {
            push(IndexKind::Btree, f.name);
        }
        if let Some(f) = a.shared_with.and_then(stored) {
            push(IndexKind::Members, f.name);
        }
        if let Some(f) = a
            .public_field
            .and_then(stored)
            .filter(|f| matches!(f.kind, FieldKind::Bool))
        {
            push(IndexKind::Btree, f.name);
        }
    }
    for g in m.governed_fields() {
        if stored(g).is_some() {
            push(IndexKind::Btree, g);
        }
    }
    if m.ext.system_fields && stored("created_at").is_some() {
        push(IndexKind::Btree, "created_at");
    }
    out
}

/// The declared indexes that are not the same as an automatic one: those count, and those are
/// built (a declared index equal to an automatic one is neither counted nor built twice).
pub fn declared_effective(m: &ModelDef) -> Vec<&IndexDef> {
    let auto = automatic(m);
    let mut out: Vec<&IndexDef> = Vec::new();
    for d in &m.ext.indexes {
        if !auto.contains(d) && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// Whether a value of the text field `field` of `m` is held to [`INDEXED_TEXT_MAX_BYTES`]: the
/// field is a column of a declared or automatic btree index (a GIN index has no such limit), or
/// of a D57 unique index.
pub fn is_text_indexed(m: &ModelDef, field: &FieldDef) -> bool {
    // A typed model's records are in a table of its own, which has none of these indexes yet
    // (D104 Decision 8): its text fields are held to no btree limit, as the source's are not.
    if m.ext.typed.is_some() {
        return false;
    }
    if field.unique.is_some() {
        return true;
    }
    let in_unique_scope = m.fields.iter().any(|f| {
        f.unique
            .as_ref()
            .is_some_and(|u| u.with.contains(&field.name))
    });
    in_unique_scope
        || m.ext
            .indexes
            .iter()
            .chain(automatic(m).iter())
            .any(|d| d.kind == IndexKind::Btree && d.cols.iter().any(|(c, _)| *c == field.name))
}

/// The groups of text fields that make up one btree row together, for every group of two or more:
/// the columns of each declared and automatic btree index, and a D57 unique field with its
/// `unique_with` fields. A value written to any of them counts toward
/// [`INDEXED_ROW_TEXT_MAX_BYTES`] with the others of its group.
pub fn text_row_groups(m: &ModelDef) -> Vec<Vec<&'static str>> {
    if m.ext.typed.is_some() {
        return Vec::new();
    }
    let is_text = |n: &str| {
        field_of(m, n).is_some_and(|f| {
            f.computed.is_none() && matches!(f.kind, FieldKind::Text | FieldKind::LongText)
        })
    };
    let mut out: Vec<Vec<&'static str>> = Vec::new();
    let mut add = |g: Vec<&'static str>| {
        if g.len() >= 2 && !out.contains(&g) {
            out.push(g);
        }
    };
    for d in m.ext.indexes.iter().chain(automatic(m).iter()) {
        if d.kind == IndexKind::Btree {
            add(d
                .cols
                .iter()
                .map(|(c, _)| *c)
                .filter(|c| is_text(c))
                .collect());
        }
    }
    for f in &m.fields {
        if let Some(u) = &f.unique {
            let mut g: Vec<&'static str> = vec![f.name];
            g.extend(u.with.iter().copied());
            add(g.into_iter().filter(|c| is_text(c)).collect());
        }
    }
    out
}

fn field_of<'a>(m: &'a ModelDef, name: &str) -> Option<&'a FieldDef> {
    m.fields.iter().find(|f| f.name == name)
}

/// Why `f` cannot be a column of an index or a field of a `where`, if it cannot.
fn not_indexable(f: &FieldDef) -> Option<&'static str> {
    if f.computed.is_some() {
        Some("is computed, so it is not stored")
    } else if matches!(f.kind, FieldKind::Image(_) | FieldKind::File(_)) {
        Some("is an image or file field, whose value is a blob id and not indexed")
    } else if matches!(f.kind, FieldKind::Json | FieldKind::TextList) {
        Some("is a json or text_list field, which has no sort key and is not indexed")
    } else {
        None
    }
}

/// The problems of one declared index; `at` names the model and the position.
fn problems_of(m: &ModelDef, d: &IndexDef, at: &str, out: &mut Vec<String>) {
    if d.kind == IndexKind::Members {
        out.push(format!(
            "{at}: a members index is made automatically for access.shared_with and cannot be declared"
        ));
        return;
    }
    if d.cols.is_empty() || d.cols.len() > MAX_COLUMNS {
        out.push(format!(
            "{at}: an index has 1 to {MAX_COLUMNS} fields, this one has {}",
            d.cols.len()
        ));
    }
    let mut seen = Vec::new();
    for (c, desc) in &d.cols {
        if seen.contains(c) {
            out.push(format!("{at}: the field {c} is listed twice"));
        }
        seen.push(*c);
        let Some(f) = field_of(m, c) else {
            out.push(format!(
                "{at}: {c} is not a field of {} (an index lists fields of its own model)",
                m.name
            ));
            continue;
        };
        if let Some(why) = not_indexable(f) {
            out.push(format!("{at}: {c} {why}"));
        } else if d.kind == IndexKind::Btree && matches!(f.kind, FieldKind::LongText) {
            out.push(format!(
                "{at}: a btree index cannot be made on the long text field {c}; use kind = \"trigram\" for contains"
            ));
        } else if d.kind == IndexKind::Trigram {
            if !matches!(f.kind, FieldKind::Text | FieldKind::LongText) {
                out.push(format!(
                    "{at}: a trigram index needs a text or long text field, and {c} is {}",
                    f.kind.name()
                ));
            }
            if *desc {
                out.push(format!("{at}: a trigram index has no direction"));
            }
        }
    }
    if d.kind == IndexKind::Trigram {
        if d.cols.len() != 1 {
            out.push(format!(
                "{at}: a trigram index is on exactly one field, alone"
            ));
        }
        if !d.filter.is_empty() {
            out.push(format!("{at}: a trigram index takes no where"));
        }
    }
    if d.filter.len() > MAX_CONDITIONS {
        out.push(format!(
            "{at}: where has at most {MAX_CONDITIONS} conditions, this one has {}",
            d.filter.len()
        ));
    }
    for c in &d.filter {
        condition_problems(m, c, at, out);
    }
}

fn condition_problems(m: &ModelDef, c: &IndexCond, at: &str, out: &mut Vec<String>) {
    let Some(f) = field_of(m, c.field) else {
        out.push(format!(
            "{at}: where: {} is not a field of {}",
            c.field, m.name
        ));
        return;
    };
    if let Some(why) = not_indexable(f) {
        out.push(format!("{at}: where: {} {why}", c.field));
        return;
    }
    if matches!(f.kind, FieldKind::Decimal { .. }) {
        out.push(format!(
            "{at}: where: {} is a decimal; a condition on a decimal is not supported",
            c.field
        ));
        return;
    }
    if matches!(f.kind, FieldKind::LongText) {
        out.push(format!("{at}: where: {} is a long text field", c.field));
        return;
    }
    match c.op {
        CondOp::IsNull(_) => {
            if !c.values.is_empty() {
                out.push(format!(
                    "{at}: where: is_null on {} takes no value",
                    c.field
                ));
            }
            return;
        }
        CondOp::Eq | CondOp::Ne if c.values.len() != 1 => out.push(format!(
            "{at}: where: eq and ne on {} take exactly one value",
            c.field
        )),
        CondOp::In if c.values.is_empty() || c.values.len() > MAX_IN_VALUES => out.push(format!(
            "{at}: where: in on {} takes 1 to {MAX_IN_VALUES} values",
            c.field
        )),
        _ => {}
    }
    for v in &c.values {
        let fits = match (&f.kind, v) {
            (FieldKind::Number | FieldKind::Money, Lit::Int(_)) => true,
            (FieldKind::Bool, Lit::Bool(_)) => true,
            (FieldKind::Text | FieldKind::Ref(_), Lit::Text(t)) => where_value_ok(t),
            (FieldKind::Select(o), Lit::Text(t)) => where_value_ok(t) && o.contains(&t.as_str()),
            (FieldKind::Date, Lit::Text(t)) => {
                where_value_ok(t) && t.len() == 10 && t.as_bytes()[4] == b'-'
            }
            (FieldKind::Datetime, Lit::Text(t)) => where_value_ok(t),
            _ => false,
        };
        if !fits {
            out.push(format!(
                "{at}: where: a value for {} (a {} field) must be of its kind and match [A-Za-z0-9 _.@:+-]{{0,64}}",
                c.field,
                f.kind.name()
            ));
        }
    }
}

/// The gate of the declared indexes of a package: each index, the cap of 12 per model, 24 per
/// model with the automatic ones and 60 per package. Every message begins with the package and
/// the model.
pub fn check(m: &Module, v: &mut Vec<Violation>) {
    let mut total = 0usize;
    for model in &m.models {
        let mp = format!("{}.{}", m.id, model.name);
        let mut found = Vec::new();
        for (i, d) in model.ext.indexes.iter().enumerate() {
            problems_of(model, d, &format!("index {}", i + 1), &mut found);
        }
        for p in found {
            v.push(Violation {
                path: mp.clone(),
                problem: p,
            });
        }
        let declared = declared_effective(model).len();
        total += declared;
        if declared > MAX_DECLARED_PER_MODEL {
            v.push(Violation {
                path: mp.clone(),
                problem: format!(
                    "package {} declares {declared} indexes on model {}; at most {MAX_DECLARED_PER_MODEL} (an index equal to an automatic one is not counted)",
                    m.id, model.name
                ),
            });
        }
        let all = declared + automatic(model).len();
        if all > MAX_PER_MODEL {
            v.push(Violation {
                path: mp.clone(),
                problem: format!(
                    "package {} gives model {} {all} indexes with the automatic ones; at most {MAX_PER_MODEL}",
                    m.id, model.name
                ),
            });
        }
    }
    if total > MAX_DECLARED_PER_PACKAGE {
        v.push(Violation {
            path: m.id.clone(),
            problem: format!(
                "package {} declares {total} indexes; at most {MAX_DECLARED_PER_PACKAGE} per package",
                m.id
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_where_grammar() {
        assert!(where_value_ok(""));
        assert!(where_value_ok("a b_c.d@e:f+g-h"));
        assert!(where_value_ok(&"x".repeat(64)));
        assert!(!where_value_ok(&"x".repeat(65)));
        for bad in [
            "a'b", "a;b", "a\"b", "a\\b", "a%b", "é", "a\nb", "a(b", "a,b",
        ] {
            assert!(!where_value_ok(bad), "{bad:?}");
        }
    }
}
