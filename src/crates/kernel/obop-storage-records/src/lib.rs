//! Shared record values, write operations and key comparisons for storage.
//! These contracts are independent of any database driver.

use serde_json::Value as J;
pub type Fields = serde_json::Map<String, J>;
pub type Result<T> = std::result::Result<T, String>;

/// One step of an atomic batch (see `Backend::apply`).
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// Add a new record. Fails when the id exists.
    Insert {
        model: String,
        id: String,
        fields: Fields,
    },
    /// Create the record, or replace it entirely when it exists (migrations, version stamps).
    Put {
        model: String,
        id: String,
        fields: Fields,
    },
    /// Merge fields into an existing record. Fails when it does not exist.
    Merge {
        model: String,
        id: String,
        patch: Fields,
    },
    /// Remove an existing record. Fails when it does not exist.
    Delete { model: String, id: String },
    /// Add `delta` to the integer `field` (absent or null counts as 0) and refuse the whole batch
    /// if the result leaves `[min, max]` or overflows. With `create`, a missing record is
    /// inserted with those fields first (an upsert counter); without it a missing record is a
    /// conflict. The check and the change happen under one lock or row lock, so two callers
    /// cannot both take the last unit.
    Add {
        model: String,
        id: String,
        field: String,
        delta: i64,
        min: Option<i64>,
        max: Option<i64>,
        create: Option<Fields>,
    },
    /// Merge `patch` into a record only if every `expect` field currently equals the given value
    /// (compare-and-set, for state changes that must happen once). A missing field equals null.
    Patch {
        model: String,
        id: String,
        patch: Fields,
        expect: Vec<(String, J)>,
    },
    /// Erase the values from the change history of a record, in the same transaction and after
    /// every other step has written its entries (D75): the entries stay, with `{"t":"erased"}`
    /// where a value was, except for the fields the model's tracking keeps. Needs `apply_ctx` or
    /// `apply_checked`. Not for a pseudo-model.
    EraseHistory { model: String, id: String },
}

impl Op {
    /// The model of the record this step works on.
    pub fn model(&self) -> &str {
        match self {
            Op::Insert { model, .. }
            | Op::Put { model, .. }
            | Op::Merge { model, .. }
            | Op::Delete { model, .. }
            | Op::Add { model, .. }
            | Op::Patch { model, .. }
            | Op::EraseHistory { model, .. } => model,
        }
    }

    pub fn add(model: &str, id: &str, field: &str, delta: i64) -> Op {
        Op::Add {
            model: model.into(),
            id: id.into(),
            field: field.into(),
            delta,
            min: None,
            max: None,
            create: None,
        }
    }

    pub fn min(mut self, v: i64) -> Op {
        if let Op::Add { min, .. } = &mut self {
            *min = Some(v);
        }
        self
    }

    pub fn max(mut self, v: i64) -> Op {
        if let Op::Add { max, .. } = &mut self {
            *max = Some(v);
        }
        self
    }

    pub fn or_create(mut self, fields: Fields) -> Op {
        if let Op::Add { create, .. } = &mut self {
            *create = Some(fields);
        }
        self
    }
}

/// The first field and value of a keyed lookup, after checking that every field has a value.
pub fn unique_head<'a>(fields: &[&'a str], values: &'a [J]) -> Result<(&'a str, &'a J)> {
    match (fields.first(), values.first()) {
        (Some(f), Some(v)) if fields.len() == values.len() => Ok((*f, v)),
        _ => Err("a keyed lookup needs a value for each of one or more fields".to_string()),
    }
}

/// Whether `rec` is a record that `Backend::find_unique` returns for `fields` and `values`: the
/// first field holds the first value, and every other field holds its value or, where the stored
/// field is missing or null, the empty text. This is the rule of `unique_with` (D57), written
/// once: the command layer applies it to the records of a unit in progress and the backends to the
/// candidates the database returns.
pub fn unique_matches(rec: &Fields, fields: &[&str], values: &[J]) -> bool {
    let (Some((first, rest)), Some((want, wanted))) = (fields.split_first(), values.split_first())
    else {
        return false;
    };
    rec.get(*first) == Some(want)
        && rest.len() == wanted.len()
        && rest.iter().zip(wanted).all(|(f, w)| match rec.get(*f) {
            None | Some(J::Null) => matches!(w, J::String(s) if s.is_empty()),
            Some(v) => v == w,
        })
}

/// One compare-and-set of a text field of a record.
#[derive(Debug, Clone)]
pub struct Swap {
    pub model: String,
    pub id: String,
    pub field: String,
    pub old: String,
    pub new: String,
}

/// One stored record: model, id, fields.
pub type Row = (String, String, Fields);
/// Receives the batches of `Backend::export`.
pub type RowSink<'a> = dyn FnMut(&[Row]) -> Result<()> + 'a;

/// A name `Backend::drop_unique_index` may drop: an identifier that starts with `obop_uq_`.
pub fn unique_index_ident(name: &str) -> Result<&str> {
    let n = ident(name)?;
    if n.starts_with("obop_uq_") {
        Ok(n)
    } else {
        Err(format!(
            "{name:?} is not the name of a unique index of obop"
        ))
    }
}

/// Names that go into DDL: lowercase letters, digits and underscore.
pub fn ident(s: &str) -> Result<&str> {
    if !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        Ok(s)
    } else {
        Err(format!("{s:?} is not an identifier"))
    }
}
