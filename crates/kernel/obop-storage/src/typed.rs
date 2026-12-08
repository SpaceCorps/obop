//! The typed layout of a model (D104): its own table with real columns on PostgreSQL, and the
//! contract that every backend keeps for such a model.
//!
//! This file is the part that needs no connection: the declaration of a model's table
//! ([`TypedSpec`]: key, exact column types, defaults, identities, generated columns, enums, a
//! collation per text field), the values each column can hold ([`PgType::canon`]), and the write
//! contract of D104 Decision 2 ([`TypedSpec::write`]), which `run_ops` applies on memory, SQLite
//! and PostgreSQL alike. `pg_typed` writes the SQL.
//!
//! A typed model has a closed set of keys, and a value that its column cannot hold is refused,
//! whole, with the model, the record and the field named and never the value. What PostgreSQL
//! computes (a default such as `now()`, a generated column, a sequence) it computes on PostgreSQL
//! ([`Side::Database`]); memory and SQLite compute the same closed forms themselves
//! ([`Side::Obop`]).

use crate::typed_num::{Num, uuid_canonical};
use crate::{Fields, J, Result, ident};

// ---- column types -----------------------------------------------------------------------------

/// A PostgreSQL column type, from the closed list of D104 Decision 3.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PgType {
    Text,
    Uuid,
    SmallInt,
    Integer,
    BigInt,
    /// Unconstrained `numeric`: each value keeps its own scale.
    Numeric,
    /// `numeric(p, s)`.
    NumericPs {
        precision: u8,
        scale: u8,
    },
    Date,
    Timestamptz,
    Boolean,
    Jsonb,
    TextArray,
    /// A declared enum type, by name.
    Enum(String),
}

impl PgType {
    /// Parse the declaration of a manifest (`pg_type = "..."`).
    pub fn parse(s: &str) -> Option<PgType> {
        let t = s.trim();
        if let Some(name) = t.strip_prefix("enum:") {
            return ident(name).ok().map(|n| PgType::Enum(n.to_string()));
        }
        if let Some(rest) = t.strip_prefix("numeric(").and_then(|r| r.strip_suffix(')')) {
            let (p, sc) = rest.split_once(',')?;
            let (precision, scale): (u8, u8) = (p.trim().parse().ok()?, sc.trim().parse().ok()?);
            return ((1..=38).contains(&precision) && scale <= precision)
                .then_some(PgType::NumericPs { precision, scale });
        }
        Some(match t {
            "text" => PgType::Text,
            "uuid" => PgType::Uuid,
            "smallint" => PgType::SmallInt,
            "integer" => PgType::Integer,
            "bigint" => PgType::BigInt,
            "numeric" => PgType::Numeric,
            "date" => PgType::Date,
            "timestamptz" => PgType::Timestamptz,
            "boolean" => PgType::Boolean,
            "jsonb" => PgType::Jsonb,
            "text[]" => PgType::TextArray,
            _ => return None,
        })
    }

    /// The type as the DDL writes it. The name of an enum is a validated identifier, quoted.
    pub fn sql(&self) -> String {
        match self {
            PgType::Text => "text".into(),
            PgType::Uuid => "uuid".into(),
            PgType::SmallInt => "smallint".into(),
            PgType::Integer => "integer".into(),
            PgType::BigInt => "bigint".into(),
            PgType::Numeric => "numeric".into(),
            PgType::NumericPs { precision, scale } => format!("numeric({precision},{scale})"),
            PgType::Date => "date".into(),
            PgType::Timestamptz => "timestamptz".into(),
            PgType::Boolean => "boolean".into(),
            PgType::Jsonb => "jsonb".into(),
            PgType::TextArray => "text[]".into(),
            PgType::Enum(n) => format!("\"{n}\""),
        }
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, PgType::SmallInt | PgType::Integer | PgType::BigInt)
    }

    pub fn is_text(&self) -> bool {
        matches!(self, PgType::Text)
    }
}

fn no_nul(s: &str) -> bool {
    !s.contains('\0')
}

fn json_ok(v: &J) -> bool {
    match v {
        J::String(s) => no_nul(s),
        J::Array(a) => a.iter().all(json_ok),
        J::Object(o) => o.iter().all(|(k, v)| no_nul(k) && json_ok(v)),
        _ => true,
    }
}

impl PgType {
    /// The value a column of this type holds for `v`, in the form of the record's document, or
    /// the reason it cannot hold it (never the value). `v` is neither absent nor JSON null.
    /// `labels` are the labels of the enum type, in order, for an `Enum`.
    pub fn canon(&self, v: &J, labels: &[String]) -> std::result::Result<J, &'static str> {
        match self {
            PgType::Text => match v {
                J::String(s) if no_nul(s) => Ok(v.clone()),
                J::String(_) => Err("text with a NUL cannot be stored"),
                _ => Err("must be text"),
            },
            PgType::Uuid => match v {
                J::String(s) => uuid_canonical(s).map(J::String).ok_or("must be a uuid"),
                _ => Err("must be a uuid"),
            },
            PgType::SmallInt | PgType::Integer | PgType::BigInt => {
                let n = v.as_i64().ok_or("must be a whole number")?;
                let (lo, hi) = match self {
                    PgType::SmallInt => (i64::from(i16::MIN), i64::from(i16::MAX)),
                    PgType::Integer => (i64::from(i32::MIN), i64::from(i32::MAX)),
                    _ => (i64::MIN, i64::MAX),
                };
                if (lo..=hi).contains(&n) {
                    Ok(J::from(n))
                } else {
                    Err("is out of range for its column")
                }
            }
            PgType::Numeric => match v {
                J::String(s) => Num::parse(s)
                    .map(|n| J::String(n.print()))
                    .ok_or("must be a number written as text"),
                _ => Err("must be a number written as text"),
            },
            PgType::NumericPs { precision, scale } => match v {
                J::String(s) => {
                    let n = Num::parse(s).ok_or("must be a decimal written as text")?;
                    if !n.is_finite() {
                        return Err("must be a finite decimal");
                    }
                    n.fit(usize::from(*precision), usize::from(*scale))
                        .map(|n| J::String(n.print()))
                        .ok_or("has too many digits for its column")
                }
                _ => Err("must be a decimal written as text"),
            },
            PgType::Date => match v {
                J::String(s) if crate::typed_time::date_key(s).is_some() => Ok(v.clone()),
                _ => Err("must be a calendar date, YYYY-MM-DD, or infinity"),
            },
            PgType::Timestamptz => match v {
                J::String(s) if crate::typed_time::instant_key(s).is_some() => Ok(v.clone()),
                _ => Err("must be an instant in the form YYYY-MM-DDTHH:MM:SS.ffffffZ, or infinity"),
            },
            PgType::Boolean => match v {
                J::Bool(_) => Ok(v.clone()),
                _ => Err("must be true or false"),
            },
            PgType::Jsonb => {
                if json_ok(v) {
                    Ok(v.clone())
                } else {
                    Err("holds text with a NUL, which jsonb cannot store")
                }
            }
            PgType::TextArray => match v {
                // A PostgreSQL array holds NULL elements, each kept in its place (D104 Decision 2,
                // amended 2026-12-02, OR-47).
                J::Array(a)
                    if a.iter()
                        .all(|e| e.is_null() || matches!(e, J::String(s) if no_nul(s))) =>
                {
                    Ok(v.clone())
                }
                _ => Err("must be a list of texts or nulls"),
            },
            PgType::Enum(_) => match v {
                J::String(s) if labels.iter().any(|l| l == s) => Ok(v.clone()),
                _ => Err("is not one of the labels of its type"),
            },
        }
    }
}

// ---- declarations -----------------------------------------------------------------------------

/// A declared enum type (`[[pg_enum]]`): its labels in sort order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumDef {
    pub name: String,
    pub labels: Vec<String>,
}

/// The default of a column: one of the closed forms of D104 Decision 3.
#[derive(Clone, Debug, PartialEq)]
pub enum DefaultForm {
    /// A literal of the column's type, in the form of the document.
    Literal(J),
    /// `now()`.
    Now,
    /// `CURRENT_DATE`.
    CurrentDate,
    /// `(now() AT TIME ZONE '<zone>')::date`.
    DateInZone(String),
    /// `gen_random_uuid()`.
    RandomUuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    /// `GENERATED ALWAYS AS IDENTITY`.
    Always,
    /// `GENERATED BY DEFAULT AS IDENTITY`.
    ByDefault,
}

/// One stored field of a typed model, and the column it is.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedField {
    pub name: String,
    pub ty: PgType,
    pub not_null: bool,
    pub default: Option<DefaultForm>,
    pub identity: Option<Identity>,
    /// A stored generated column: the expression as the author wrote it and its parsed tree.
    pub generated: Option<Gen>,
    /// `COLLATE "x"` of a text column.
    pub collation: Option<String>,
}

impl TypedField {
    pub fn new(name: &str, ty: PgType) -> TypedField {
        TypedField {
            name: name.into(),
            ty,
            not_null: false,
            default: None,
            identity: None,
            generated: None,
            collation: None,
        }
    }

    /// The database gives this column a value when a create leaves it out.
    fn db_fills(&self) -> bool {
        self.identity.is_some()
            || self.generated.is_some()
            || matches!(
                self.default,
                Some(
                    DefaultForm::Now
                        | DefaultForm::CurrentDate
                        | DefaultForm::DateInZone(_)
                        | DefaultForm::RandomUuid
                )
            )
    }

    /// The column cannot be written: PostgreSQL computes it.
    pub fn read_only(&self) -> bool {
        self.generated.is_some() || self.identity == Some(Identity::Always)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdType {
    Text,
    Uuid,
    BigInt,
    Integer,
    SmallInt,
}

impl IdType {
    pub fn parse(s: &str) -> Option<IdType> {
        Some(match s {
            "text" => IdType::Text,
            "uuid" => IdType::Uuid,
            "bigint" => IdType::BigInt,
            "integer" => IdType::Integer,
            "smallint" => IdType::SmallInt,
            _ => return None,
        })
    }

    pub fn pg(self) -> PgType {
        match self {
            IdType::Text => PgType::Text,
            IdType::Uuid => PgType::Uuid,
            IdType::BigInt => PgType::BigInt,
            IdType::Integer => PgType::Integer,
            IdType::SmallInt => PgType::SmallInt,
        }
    }

    pub fn is_integer(self) -> bool {
        matches!(self, IdType::BigInt | IdType::Integer | IdType::SmallInt)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdDefault {
    None,
    /// `DEFAULT gen_random_uuid()`.
    Uuid,
    /// A sequence the column owns and draws from (`bigserial`).
    Sequence,
    /// `GENERATED ALWAYS AS IDENTITY`.
    Identity,
    /// `GENERATED BY DEFAULT AS IDENTITY`.
    IdentityByDefault,
}

impl IdDefault {
    pub fn parse(s: &str) -> Option<IdDefault> {
        Some(match s {
            "none" => IdDefault::None,
            "uuid" => IdDefault::Uuid,
            "sequence" => IdDefault::Sequence,
            "identity" => IdDefault::Identity,
            "identity_by_default" => IdDefault::IdentityByDefault,
            _ => return None,
        })
    }
}

/// The table of one typed model.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedSpec {
    pub model: String,
    pub id_type: IdType,
    pub id_default: IdDefault,
    pub fields: Vec<TypedField>,
    pub enums: Vec<EnumDef>,
}

/// Who computes what the database would: PostgreSQL or obop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The write goes to a PostgreSQL table: the database computes defaults such as `now()`,
    /// generated columns and sequences; they are left out of the record.
    Database,
    /// Memory and SQLite hold documents: obop computes the same closed forms.
    Obop,
}

impl TypedSpec {
    /// Check the declaration and make the spec. The names are identifiers (they reach DDL only
    /// double-quoted and validated), a column of an enum type names a declared enum, a generated
    /// expression reads only the stored columns of the table, and so on.
    pub fn new(
        model: &str,
        id_type: IdType,
        id_default: IdDefault,
        fields: Vec<TypedField>,
        enums: Vec<EnumDef>,
    ) -> Result<TypedSpec> {
        let bad = |why: String| Err(format!("{model}: {why}"));
        ident(model)?;
        if model.len() > 63 || model.starts_with("obop_") || model.starts_with("pg_") {
            return bad("a typed model's name is at most 63 characters and does not begin with obop_ or pg_".into());
        }
        match (id_default, id_type) {
            (IdDefault::Uuid, t) if t != IdType::Uuid => {
                return bad("id_default uuid needs id_type uuid".into());
            }
            (IdDefault::Sequence | IdDefault::Identity | IdDefault::IdentityByDefault, t)
                if !t.is_integer() =>
            {
                return bad("a sequence or an identity needs an integer id_type".into());
            }
            _ => {}
        }
        let mut seen = std::collections::BTreeSet::new();
        for e in &enums {
            if ident(&e.name).is_err()
                || e.name.len() > 63
                || e.name.starts_with("obop_")
                || e.name.starts_with("pg_")
            {
                return bad(format!("enum name {:?} is not allowed", e.name));
            }
            if e.labels.is_empty()
                || e.labels
                    .iter()
                    .any(|l| l.is_empty() || l.len() > 63 || l.contains('\0'))
            {
                return bad(format!("the labels of enum {} are not allowed", e.name));
            }
        }
        for f in &fields {
            ident(&f.name)?;
            if f.name.len() > 63 || f.name.starts_with("obop_") || f.name == "id" {
                return bad(format!("field name {:?} is not allowed", f.name));
            }
            if !seen.insert(f.name.clone()) {
                return bad(format!("field {} is declared twice", f.name));
            }
            if let PgType::Enum(n) = &f.ty
                && !enums.iter().any(|e| &e.name == n)
            {
                return bad(format!(
                    "field {} names an enum that is not declared",
                    f.name
                ));
            }
            if let Some(c) = &f.collation {
                let ok = !c.is_empty()
                    && c.len() <= 63
                    && c.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_.@-".contains(c));
                if !ok || !f.ty.is_text() {
                    return bad(format!(
                        "field {} has a collation that is not allowed",
                        f.name
                    ));
                }
            }
            if f.identity.is_some() && !f.ty.is_integer() {
                return bad(format!(
                    "field {} is an identity but not an integer",
                    f.name
                ));
            }
            let extras = usize::from(f.default.is_some())
                + usize::from(f.identity.is_some())
                + usize::from(f.generated.is_some());
            if extras > 1 {
                return bad(format!(
                    "field {} has more than one of default, identity and generated",
                    f.name
                ));
            }
        }
        // A generated column reads the stored columns of its own table and not itself.
        for f in &fields {
            if let Some(g) = &f.generated {
                for r in g.reads() {
                    let ok = fields
                        .iter()
                        .any(|o| o.name == r && o.name != f.name && o.generated.is_none());
                    if !ok {
                        return bad(format!(
                            "generated field {} reads {r}, which is not a stored field",
                            f.name
                        ));
                    }
                }
            }
        }
        let spec = TypedSpec {
            model: model.into(),
            id_type,
            id_default,
            fields,
            enums,
        };
        for f in &spec.fields {
            if let Some(DefaultForm::Literal(v)) = &f.default {
                spec.canon_field(f, v)
                    .map_err(|e| format!("{model}.{}: its default {e}", f.name))?;
            }
        }
        Ok(spec)
    }

    pub fn field(&self, name: &str) -> Option<&TypedField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Whether a JSON null of the field `name` is a value of its own: it is in a written `json`
    /// field, stored as `'null'` and apart from an absent key (D104 Decision 2, amended
    /// 2026-12-02, OR-47). In a field of every other kind, and in a generated one, a null is
    /// the one empty value and is not kept.
    pub fn keeps_null(&self, name: &str) -> bool {
        self.field(name)
            .is_some_and(|f| f.ty == PgType::Jsonb && f.generated.is_none())
    }

    /// The fields whose JSON null is kept ([`TypedSpec::keeps_null`]).
    pub fn null_keeping_fields(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| self.keeps_null(&f.name))
            .map(|f| f.name.clone())
            .collect()
    }

    fn labels(&self, ty: &PgType) -> &[String] {
        match ty {
            PgType::Enum(n) => self
                .enums
                .iter()
                .find(|e| &e.name == n)
                .map_or(&[], |e| e.labels.as_slice()),
            _ => &[],
        }
    }

    /// The value as the column of `name` holds it (a uuid in its lower-case form, a numeric as
    /// the database prints it), or `None` when the field is not a column or cannot hold `v`. A
    /// caller that compares values (a uniqueness rule, a reference) does so on this form.
    pub fn canon_value(&self, name: &str, v: &J) -> Option<J> {
        if v.is_null() {
            return None;
        }
        self.canon_field(self.field(name)?, v).ok()
    }

    /// As [`TypedSpec::canon_value`], with the reason when the column cannot hold the value. The
    /// reason never contains the value. A field that is not a column is `Err("is not a field of
    /// this typed model")`.
    pub fn canon_reason(&self, name: &str, v: &J) -> std::result::Result<J, &'static str> {
        let f = self
            .field(name)
            .ok_or("is not a field of this typed model")?;
        self.canon_field(f, v)
    }

    fn canon_field(&self, f: &TypedField, v: &J) -> std::result::Result<J, &'static str> {
        f.ty.canon(v, self.labels(&f.ty))
    }

    /// The id as PostgreSQL prints it for the key's type, or the reason it cannot be one.
    pub fn canon_id(&self, id: &str) -> std::result::Result<String, &'static str> {
        match self.id_type {
            IdType::Text => {
                if no_nul(id) && !id.is_empty() {
                    Ok(id.to_string())
                } else {
                    Err("is not a usable id")
                }
            }
            IdType::Uuid => uuid_canonical(id).ok_or("is not a uuid"),
            t => {
                // PostgreSQL's integer input: optional sign, digits, surrounding white space.
                let n: i64 = id.trim().parse().map_err(|_| "is not a whole number")?;
                let (lo, hi) = match t {
                    IdType::SmallInt => (i64::from(i16::MIN), i64::from(i16::MAX)),
                    IdType::Integer => (i64::from(i32::MIN), i64::from(i32::MAX)),
                    _ => (i64::MIN, i64::MAX),
                };
                if (lo..=hi).contains(&n) {
                    Ok(n.to_string())
                } else {
                    Err("is out of range for its key")
                }
            }
        }
    }

    /// The key draws its own value (a uuid default, a sequence or an identity).
    pub fn id_is_drawn(&self) -> bool {
        self.id_default != IdDefault::None
    }

    /// The fields obop computes on memory and SQLite cannot be computed there: the model's
    /// generated expression needs PostgreSQL. `None` when every one can be computed.
    pub fn needs_postgres(&self) -> Option<String> {
        self.fields.iter().find_map(|f| {
            f.generated.as_ref().and_then(|g| {
                g.obop_cannot()
                    .map(|why| format!("{}.{}: {why}", self.model, f.name))
            })
        })
    }

    /// The write contract of D104 Decision 2 for one record: `rec` is the whole record to be
    /// stored (the old one with the patch applied, or the new one), `existing` the stored one of an
    /// update. Returns the record as the column holds it. Refuses, naming the model, the record
    /// and the field and never a value, a key outside the stored fields, a value the column cannot
    /// hold, a change of a generated field or an `identity always` field, and a `not_null` field
    /// with no value.
    pub fn write(
        &self,
        id: &str,
        existing: Option<&Fields>,
        rec: Fields,
        side: Side,
    ) -> Result<Fields> {
        let refuse = |what: &str, why: &str| -> Result<Fields> {
            Err(format!("{} {id}: {what} {why}", self.model))
        };
        let mut out = Fields::new();
        for (k, v) in &rec {
            let Some(f) = self.field(k) else {
                return refuse(k, "is not a field of this typed model");
            };
            if v.is_null() {
                // A JSON null and an absent key are one value in a field of every kind but
                // `jsonb`, and a typed model stores neither there. In a `jsonb` field a JSON null
                // is a value of its own, stored as `'null'`, and stays apart from an absent key
                // (D104 Decision 2, amended 2026-12-02, OR-47).
                if f.ty == PgType::Jsonb && !f.read_only() {
                    out.insert(k.clone(), J::Null);
                }
                continue;
            }
            let old = existing.and_then(|e| e.get(k));
            if f.read_only() {
                // The database computes it: a write may only leave it as it is.
                if old != Some(v) {
                    return refuse(k, "is computed by the database and cannot be written");
                }
                out.insert(k.clone(), v.clone());
                continue;
            }
            if old == Some(v) {
                // A value that the write does not change is not checked again (D90's rule).
                out.insert(k.clone(), v.clone());
                continue;
            }
            match self.canon_field(f, v) {
                Ok(c) => {
                    out.insert(k.clone(), c);
                }
                Err(why) => return refuse(k, why),
            }
        }
        if existing.is_none() {
            // Defaults, for a field the create left out.
            for f in &self.fields {
                if out.contains_key(&f.name) || f.generated.is_some() {
                    continue;
                }
                if f.identity.is_some() {
                    continue;
                }
                match &f.default {
                    Some(DefaultForm::Literal(v)) => {
                        let c = self
                            .canon_field(f, v)
                            .or_else(|e| refuse(&f.name, e).map(|_| J::Null).map_err(|_| e))
                            .unwrap_or(J::Null);
                        out.insert(f.name.clone(), c);
                    }
                    Some(d) if side == Side::Obop => {
                        out.insert(f.name.clone(), obop_default(d));
                    }
                    _ => {}
                }
            }
        }
        // Generated columns: the database computes them on PostgreSQL; obop does it elsewhere.
        if side == Side::Obop {
            for f in &self.fields {
                let Some(g) = &f.generated else { continue };
                match g.eval(&out, self) {
                    Ok(None) => {
                        out.remove(&f.name);
                    }
                    Ok(Some(v)) => match self.canon_field(f, &v) {
                        Ok(c) => {
                            out.insert(f.name.clone(), c);
                        }
                        Err(why) => return refuse(&f.name, why),
                    },
                    Err(why) => return Err(format!("{} {id}: {} {why}", self.model, f.name)),
                }
            }
        } else {
            for f in &self.fields {
                if f.generated.is_some() && existing.is_none() {
                    out.remove(&f.name);
                }
            }
        }
        for f in &self.fields {
            if f.not_null && !out.contains_key(&f.name) {
                // The database fills a column a create leaves out; a replace of a stored record
                // leaves its computed columns (generated, identity always) as they are.
                let satisfied = side == Side::Database
                    && ((f.db_fills() && existing.is_none()) || f.read_only());
                if !satisfied {
                    return refuse(&f.name, "is required by its column");
                }
            }
        }
        Ok(out)
    }
}

impl TypedSpec {
    /// The write contract of D104 Decision 2 for a model that waits for the swap and so is still
    /// stored as documents (Q171, the owner's ruling of 2026-12-02, OR-50): every key of `rec` a
    /// stored field and every value one its column can hold, returned in the form the column
    /// holds. Refuses, naming the model, the record and the field and never a value. It is the
    /// check of the values and nothing more: no default is filled in, no generated column is
    /// computed (a value for one is a claim that the plan of the swap compares with the
    /// database's), a required field may still be missing (the plan lists it) and a JSON null
    /// stays as it is. `existing` is the stored record of an update; a value the write does not
    /// change is not checked again, and neither is a null: so an undeclared key that the record
    /// already holds can be left or dropped (drop_field), but not given a new value.
    pub fn check_waiting(
        &self,
        id: &str,
        existing: Option<&Fields>,
        rec: Fields,
    ) -> Result<Fields> {
        let mut out = Fields::new();
        for (k, v) in rec {
            // A null, and a value the write leaves as it is, pass whatever the key is: a record
            // that holds an undeclared key must stay repairable (a package migration's drop_field
            // writes a null there), and a write that does not touch the key is not about it. The
            // plan of the swap lists the key while it stays.
            if v.is_null() || existing.and_then(|e| e.get(&k)) == Some(&v) {
                out.insert(k, v);
                continue;
            }
            let Some(f) = self.field(&k) else {
                return Err(format!(
                    "{} {id}: {k} is not a field of this typed model",
                    self.model
                ));
            };
            let c = self
                .canon_field(f, &v)
                .map_err(|why| format!("{} {id}: {k} {why}", self.model))?;
            out.insert(k, c);
        }
        Ok(out)
    }

    /// A record as a restore or an import holds it: every key a stored field, every value one its
    /// column can hold, nothing defaulted and nothing computed. Returns the writable values and the
    /// values the document claims for generated columns (which the database computes, and the
    /// caller compares).
    pub fn restore(&self, id: &str, doc: &Fields) -> Result<(Fields, Fields)> {
        let mut writable = Fields::new();
        let mut generated = Fields::new();
        for (k, v) in doc {
            let Some(f) = self.field(k) else {
                return Err(format!(
                    "{} {id}: {k} is not a field of this typed model",
                    self.model
                ));
            };
            if v.is_null() {
                if f.ty == PgType::Jsonb && f.generated.is_none() {
                    writable.insert(k.clone(), J::Null);
                }
                continue;
            }
            let c = self
                .canon_field(f, v)
                .map_err(|why| format!("{} {id}: {k} {why}", self.model))?;
            if f.generated.is_some() {
                generated.insert(k.clone(), c);
            } else {
                writable.insert(k.clone(), c);
            }
        }
        Ok((writable, generated))
    }

    /// The declaration as stable JSON, for the catalogue and its digest.
    pub fn to_json(&self) -> J {
        let default = |d: &DefaultForm| match d {
            DefaultForm::Literal(v) => serde_json::json!({"literal": v}),
            DefaultForm::Now => serde_json::json!("now"),
            DefaultForm::CurrentDate => serde_json::json!("current_date"),
            DefaultForm::DateInZone(z) => serde_json::json!({"date_in_zone": z}),
            DefaultForm::RandomUuid => serde_json::json!("random_uuid"),
        };
        let fields: Vec<J> = self
            .fields
            .iter()
            .map(|f| {
                serde_json::json!({
                    "name": f.name,
                    "type": f.ty.sql(),
                    "not_null": f.not_null,
                    "default": f.default.as_ref().map(default),
                    "identity": f.identity.map(|i| match i { Identity::Always => "always", Identity::ByDefault => "by_default" }),
                    "generated": f.generated.as_ref().map(Gen::sql),
                    "collation": f.collation,
                })
            })
            .collect();
        let enums: Vec<J> = self
            .enums
            .iter()
            .map(|e| serde_json::json!({"name": e.name, "labels": e.labels}))
            .collect();
        serde_json::json!({
            "model": self.model,
            "id_type": self.id_type.pg().sql(),
            "id_default": format!("{:?}", self.id_default),
            "fields": fields,
            "enums": enums,
        })
    }

    /// The SHA-256 of [`TypedSpec::to_json`].
    pub fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(self.to_json().to_string().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// The typed models a backend knows, by model name.
#[derive(Default)]
pub struct Registry {
    map: std::sync::RwLock<std::collections::BTreeMap<String, std::sync::Arc<TypedSpec>>>,
    /// Models that declare the typed layout and are stored as documents until the conversion of
    /// D104 Decision 9 runs, with the package that owns each (D104 package Q6b).
    pending: std::sync::RwLock<std::collections::BTreeMap<String, Pending>>,
    /// The package that owns each model that declares the typed layout.
    modules: std::sync::RwLock<std::collections::BTreeMap<String, String>>,
    /// The last integer id each model drew, so two draws never give the same id, as a sequence
    /// does not: a draw of a unit that is then rolled back is not given again.
    drawn: std::sync::Mutex<std::collections::BTreeMap<String, i64>>,
}

/// A model that declares the typed layout and still holds documents.
#[derive(Clone, Debug)]
pub struct Pending {
    pub spec: std::sync::Arc<TypedSpec>,
    pub module: String,
}

impl Registry {
    /// `spec` is stored in its own table from now on.
    pub fn set(&self, spec: TypedSpec) {
        self.pending
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&spec.model);
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(spec.model.clone(), std::sync::Arc::new(spec));
    }

    /// `spec` is declared, and the model is stored as documents until the conversion runs.
    pub fn set_pending(&self, spec: std::sync::Arc<TypedSpec>, module: &str) {
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&spec.model);
        self.pending
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                spec.model.clone(),
                Pending {
                    spec,
                    module: module.to_string(),
                },
            );
    }

    /// Remember the package that owns `model`.
    pub fn note_module(&self, model: &str, module: &str) {
        self.modules
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(model.to_string(), module.to_string());
    }

    /// The package that owns `model`, as `note_module` recorded it.
    pub fn module_of(&self, model: &str) -> Option<String> {
        self.modules
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(model)
            .cloned()
    }

    /// The model is stored as documents although it declares the typed layout.
    pub fn pending(&self, model: &str) -> Option<Pending> {
        self.pending
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(model)
            .cloned()
    }

    pub fn pending_all(&self) -> Vec<Pending> {
        self.pending
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Every model that declares the typed layout, in its table or not, with the spec it declares.
    pub fn declared(&self) -> Vec<std::sync::Arc<TypedSpec>> {
        let mut v = self.all();
        v.extend(self.pending_all().into_iter().map(|p| p.spec));
        v
    }

    /// Whether any model declares the typed layout.
    pub fn any_declared(&self) -> bool {
        !self.is_empty()
            || !self
                .pending
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
    }

    pub fn get(&self, model: &str) -> Option<std::sync::Arc<TypedSpec>> {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(model)
            .cloned()
    }

    /// The next id for the key of `model` on a backend that holds documents: a random uuid, or
    /// the integer after both the largest stored id and the last one drawn (a sequence never
    /// gives a value twice). `None` for a key that draws nothing, or a model not known.
    pub fn draw<'a>(&self, model: &str, existing: impl Iterator<Item = &'a str>) -> Option<String> {
        let spec = self.get(model)?;
        match spec.id_default {
            IdDefault::None => None,
            IdDefault::Uuid => Some(random_uuid()),
            _ => {
                let stored = existing
                    .filter_map(|i| i.parse::<i64>().ok())
                    .max()
                    .unwrap_or(0);
                let mut g = self.drawn.lock().unwrap_or_else(|e| e.into_inner());
                let last = g.entry(model.to_string()).or_insert(0);
                let next = (*last).max(stored).saturating_add(1);
                *last = next;
                Some(next.to_string())
            }
        }
    }

    /// Tell the registry that `model` has drawn up to `n` already (a counter that a backend kept
    /// across a restart): the next draw is after it.
    pub fn seed(&self, model: &str, n: i64) {
        let mut g = self.drawn.lock().unwrap_or_else(|e| e.into_inner());
        let last = g.entry(model.to_string()).or_insert(0);
        *last = (*last).max(n);
    }

    pub fn is_empty(&self) -> bool {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    pub fn all(&self) -> Vec<std::sync::Arc<TypedSpec>> {
        self.map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// The id of `model` as the store holds it: the canonical text of a typed model's key, else
    /// the id as it is. An id the key cannot be is returned as it is (it matches nothing).
    pub fn id(&self, model: &str, id: &str) -> String {
        if self.is_empty() {
            return id.to_string();
        }
        match self.get(model) {
            Some(spec) => spec.canon_id(id).unwrap_or_else(|_| id.to_string()),
            None => id.to_string(),
        }
    }
}

/// What obop computes for a default that PostgreSQL would compute.
fn obop_default(d: &DefaultForm) -> J {
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as i64);
    let now = obop_values::Instant::from_micros(micros).map(|i| i.canonical());
    match d {
        DefaultForm::Now => now.map_or(J::Null, J::String),
        DefaultForm::CurrentDate => now.map_or(J::Null, |n| J::String(n[..10].to_string())),
        DefaultForm::DateInZone(zone) => {
            // The date in the zone, through obop-values' zone database.
            obop_values::Instant::from_micros(micros)
                .and_then(|i| {
                    obop_values::ZoneDb::bundled()
                        .zone(zone)
                        .ok()
                        .map(|z| z.date_text(i))
                })
                .map_or(J::Null, J::String)
        }
        DefaultForm::RandomUuid => J::String(random_uuid()),
        DefaultForm::Literal(v) => v.clone(),
    }
}

/// A random (version 4) uuid, as `gen_random_uuid()` makes.
pub fn random_uuid() -> String {
    let mut b = [0u8; 16];
    // The process id, the clock and a counter through SHA-256: random enough for an id that the
    // database would otherwise draw; PostgreSQL uses its own source on PostgreSQL.
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = Sha256::new();
    h.update(N.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    h.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
            .to_le_bytes(),
    );
    h.update(std::process::id().to_le_bytes());
    let addr = &b as *const _ as usize;
    h.update(addr.to_le_bytes());
    let d = h.finalize();
    b.copy_from_slice(&d[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

// ---- generated columns ------------------------------------------------------------------------

/// A stored generated column: a small expression tree (D104 Decision 3). The DDL is printed from
/// the tree, never from the text the author wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Gen {
    pub text: String,
    tree: Expr,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Field(String),
    Str(String),
    Number(String),
    Cast(Box<Expr>, PgType),
    Neg(Box<Expr>),
    Bin(Box<Expr>, &'static str, Box<Expr>),
    Func(&'static str, Vec<Expr>),
    Extract(&'static str, Box<Expr>),
}

const FUNCS: [&str; 6] = ["lower", "upper", "coalesce", "nullif", "abs", "round"];
const EXTRACT_FIELDS: [&str; 10] = [
    "year", "month", "day", "isoyear", "week", "quarter", "dow", "isodow", "hour", "minute",
];

/// The deepest nesting the parser follows (parentheses, function arguments, unary minus). The
/// text is at most 400 bytes, so this only makes the limit explicit and the stack safe.
const MAX_DEPTH: usize = 48;

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    depth: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        if self.s[self.i..].starts_with(t.as_bytes()) {
            self.i += t.len();
            true
        } else {
            false
        }
    }

    fn word(&mut self) -> Option<String> {
        self.ws();
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_')
        {
            self.i += 1;
        }
        (self.i > start).then(|| String::from_utf8_lossy(&self.s[start..self.i]).to_string())
    }

    fn concat(&mut self) -> Option<Expr> {
        let mut l = self.sum()?;
        while self.eat("||") {
            l = Expr::Bin(Box::new(l), "||", Box::new(self.sum()?));
        }
        Some(l)
    }

    fn sum(&mut self) -> Option<Expr> {
        let mut l = self.prod()?;
        loop {
            self.ws();
            let op = match self.s.get(self.i) {
                Some(b'+') => "+",
                Some(b'-') => "-",
                _ => return Some(l),
            };
            self.i += 1;
            l = Expr::Bin(Box::new(l), op, Box::new(self.prod()?));
        }
    }

    fn prod(&mut self) -> Option<Expr> {
        let mut l = self.unary()?;
        loop {
            self.ws();
            let op = match self.s.get(self.i) {
                Some(b'*') => "*",
                Some(b'/') => "/",
                _ => return Some(l),
            };
            self.i += 1;
            l = Expr::Bin(Box::new(l), op, Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Option<Expr> {
        self.ws();
        if self.s.get(self.i) == Some(&b'-') {
            self.i += 1;
            if self.depth >= MAX_DEPTH {
                return None;
            }
            self.depth += 1;
            let inner = self.unary();
            self.depth -= 1;
            return Some(Expr::Neg(Box::new(inner?)));
        }
        let mut e = self.atom()?;
        while self.eat("::") {
            let mut t = self.word()?;
            // `numeric(p, s)` and `text[]` have punctuation the word reader stops at.
            if t == "text" && self.s[self.i..].starts_with(b"[]") {
                self.i += 2;
                t.push_str("[]");
            } else if t == "numeric" && self.s.get(self.i) == Some(&b'(') {
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i] != b')' {
                    self.i += 1;
                }
                self.i += 1;
                t.push_str(&String::from_utf8_lossy(
                    &self.s[start..self.i.min(self.s.len())],
                ));
            }
            let ty = PgType::parse(&t.replace(' ', ""))?;
            if matches!(ty, PgType::Enum(_) | PgType::Jsonb | PgType::TextArray) {
                return None;
            }
            e = Expr::Cast(Box::new(e), ty);
        }
        Some(e)
    }

    fn atom(&mut self) -> Option<Expr> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let r = self.atom_inner();
        self.depth -= 1;
        r
    }

    fn atom_inner(&mut self) -> Option<Expr> {
        self.ws();
        match *self.s.get(self.i)? {
            b'(' => {
                self.i += 1;
                let e = self.concat()?;
                self.eat(")").then_some(e)
            }
            b'\'' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    let c = *self.s.get(self.i)?;
                    self.i += 1;
                    if c == b'\'' {
                        if self.s.get(self.i) == Some(&b'\'') {
                            out.push(b'\'');
                            self.i += 1;
                            continue;
                        }
                        break;
                    }
                    out.push(c);
                }
                let s = String::from_utf8(out).ok()?;
                (!s.contains('\0')).then_some(Expr::Str(s))
            }
            c if c.is_ascii_digit() => {
                let start = self.i;
                while self.i < self.s.len()
                    && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.')
                {
                    self.i += 1;
                }
                let t = String::from_utf8_lossy(&self.s[start..self.i]).to_string();
                Num::parse(&t).filter(|n| n.is_finite())?;
                Some(Expr::Number(t))
            }
            _ => {
                let w = self.word()?.to_ascii_lowercase();
                self.ws();
                if self.s.get(self.i) != Some(&b'(') {
                    return Some(Expr::Field(w));
                }
                self.i += 1;
                if w == "extract" {
                    let field = self.word()?.to_ascii_lowercase();
                    let field = EXTRACT_FIELDS.iter().find(|f| **f == field)?;
                    if !self.word()?.eq_ignore_ascii_case("from") {
                        return None;
                    }
                    let e = self.concat()?;
                    return self.eat(")").then(|| Expr::Extract(field, Box::new(e)));
                }
                let name = FUNCS
                    .iter()
                    .find(|f| **f == w)
                    .copied()
                    .or((w == "md5").then_some("md5"))?;
                let mut args = Vec::new();
                if !self.eat(")") {
                    loop {
                        args.push(self.concat()?);
                        if self.eat(")") {
                            break;
                        }
                        if !self.eat(",") {
                            return None;
                        }
                    }
                }
                let arity_ok = match name {
                    "lower" | "upper" | "abs" | "md5" => args.len() == 1,
                    "nullif" => args.len() == 2,
                    "round" => (1..=2).contains(&args.len()),
                    _ => !args.is_empty(),
                };
                arity_ok.then_some(Expr::Func(name, args))
            }
        }
    }
}

impl Gen {
    /// Parse an expression of the closed grammar: fields of the table, literals, casts to a type of
    /// the list, `+ - * /`, `||`, `extract(<field> FROM x)` and the functions `md5`, `lower`,
    /// `upper`, `coalesce`, `nullif`, `abs` and `round`. `None` for anything else.
    pub fn parse(text: &str) -> Option<Gen> {
        // The length is checked before the parse, so a long text costs nothing.
        if text.len() > 400 {
            return None;
        }
        let mut p = Parser {
            s: text.as_bytes(),
            i: 0,
            depth: 0,
        };
        let tree = p.concat()?;
        p.ws();
        (p.i == p.s.len()).then(|| Gen {
            text: text.to_string(),
            tree,
        })
    }

    /// The fields the expression reads.
    pub fn reads(&self) -> Vec<String> {
        fn go(e: &Expr, out: &mut Vec<String>) {
            match e {
                Expr::Field(f) => out.push(f.clone()),
                Expr::Cast(x, _) | Expr::Neg(x) | Expr::Extract(_, x) => go(x, out),
                Expr::Bin(a, _, b) => {
                    go(a, out);
                    go(b, out);
                }
                Expr::Func(_, args) => args.iter().for_each(|a| go(a, out)),
                Expr::Str(_) | Expr::Number(_) => {}
            }
        }
        let mut v = Vec::new();
        go(&self.tree, &mut v);
        v
    }

    /// The SQL of the expression, printed from the tree: every node parenthesised, every name a
    /// validated identifier in double quotes, every literal re-written.
    pub fn sql(&self) -> String {
        fn go(e: &Expr) -> String {
            match e {
                Expr::Field(f) => format!("\"{f}\""),
                Expr::Str(s) => format!("'{}'", s.replace('\'', "''")),
                Expr::Number(n) => n.clone(),
                Expr::Cast(x, t) => format!("({}::{})", go(x), t.sql()),
                Expr::Neg(x) => format!("(- {})", go(x)),
                Expr::Bin(a, op, b) => format!("({} {op} {})", go(a), go(b)),
                Expr::Func(name, args) => format!(
                    "{name}({})",
                    args.iter().map(go).collect::<Vec<_>>().join(", ")
                ),
                Expr::Extract(f, x) => format!("extract({f} FROM {})", go(x)),
            }
        }
        go(&self.tree)
    }

    /// Why obop cannot compute this expression itself (memory and SQLite), if it cannot.
    fn obop_cannot(&self) -> Option<String> {
        fn go(e: &Expr) -> Option<&'static str> {
            match e {
                Expr::Bin(a, "/", _) => Some("a division is computed by PostgreSQL only").or(go(a)),
                Expr::Extract(..) => Some("extract is computed by PostgreSQL only"),
                Expr::Func("md5", _) => Some("md5 is computed by PostgreSQL only"),
                Expr::Cast(x, _) | Expr::Neg(x) => go(x),
                Expr::Bin(a, _, b) => go(a).or_else(|| go(b)),
                Expr::Func(_, args) => args.iter().find_map(go),
                _ => None,
            }
        }
        go(&self.tree).map(str::to_string)
    }

    /// The value of the expression over the record `rec`, as obop computes it (memory and
    /// SQLite). `Ok(None)` is SQL NULL.
    fn eval(&self, rec: &Fields, spec: &TypedSpec) -> std::result::Result<Option<J>, String> {
        if let Some(why) = self.obop_cannot() {
            return Err(format!("needs PostgreSQL: {why}"));
        }
        Ok(match eval(&self.tree, rec, spec)? {
            V::Null => None,
            V::Text(s) => Some(J::String(s)),
            V::Int(n) => match i64::try_from(n) {
                Ok(n) => Some(J::from(n)),
                Err(_) => return Err("overflows".into()),
            },
            V::Num(n) => Some(J::String(n.print())),
        })
    }
}

#[derive(Clone, Debug)]
enum V {
    Null,
    Text(String),
    Int(i128),
    Num(Num),
}

fn as_num(v: &V) -> Option<Num> {
    match v {
        V::Int(n) => Num::parse(&n.to_string()),
        V::Num(n) => Some(n.clone()),
        _ => None,
    }
}

fn eval(e: &Expr, rec: &Fields, spec: &TypedSpec) -> std::result::Result<V, String> {
    let unsupported = || "this expression cannot be computed outside PostgreSQL".to_string();
    Ok(match e {
        Expr::Field(f) => {
            let tf = spec.field(f).ok_or_else(unsupported)?;
            match rec.get(f) {
                None | Some(J::Null) => V::Null,
                Some(v) => match (&tf.ty, v) {
                    (PgType::Text | PgType::Uuid | PgType::Enum(_), J::String(s)) => {
                        V::Text(s.clone())
                    }
                    (PgType::SmallInt | PgType::Integer | PgType::BigInt, J::Number(n)) => {
                        V::Int(i128::from(n.as_i64().ok_or_else(unsupported)?))
                    }
                    (PgType::Numeric | PgType::NumericPs { .. }, J::String(s)) => {
                        V::Num(Num::parse(s).ok_or_else(unsupported)?)
                    }
                    _ => return Err(unsupported()),
                },
            }
        }
        Expr::Str(s) => V::Text(s.clone()),
        Expr::Number(n) => {
            if n.contains('.') {
                V::Num(Num::parse(n).ok_or_else(unsupported)?)
            } else {
                V::Int(n.parse().map_err(|_| unsupported())?)
            }
        }
        Expr::Neg(x) => match eval(x, rec, spec)? {
            V::Null => V::Null,
            V::Int(n) => V::Int(-n),
            V::Num(n) => V::Num(
                Num::parse("0")
                    .and_then(|z| z.add(&n, true))
                    .ok_or_else(unsupported)?,
            ),
            V::Text(_) => return Err(unsupported()),
        },
        Expr::Cast(x, t) => match (eval(x, rec, spec)?, t) {
            (V::Null, _) => V::Null,
            (V::Text(s), PgType::Text) => V::Text(s),
            (V::Int(n), PgType::Text) => V::Text(n.to_string()),
            (V::Num(n), PgType::Text) => V::Text(n.print()),
            (V::Int(n), PgType::Numeric) => {
                V::Num(Num::parse(&n.to_string()).ok_or_else(unsupported)?)
            }
            (V::Num(n), PgType::Numeric) => V::Num(n),
            (V::Int(n), PgType::BigInt | PgType::Integer | PgType::SmallInt) => V::Int(n),
            (V::Num(n), PgType::BigInt | PgType::Integer | PgType::SmallInt) => {
                let r = n.round(0).ok_or_else(unsupported)?;
                V::Int(r.print().parse().map_err(|_| unsupported())?)
            }
            _ => return Err(unsupported()),
        },
        Expr::Bin(a, op, b) => {
            let (x, y) = (eval(a, rec, spec)?, eval(b, rec, spec)?);
            if matches!(x, V::Null) || matches!(y, V::Null) {
                return Ok(V::Null);
            }
            match *op {
                "||" => {
                    let t = |v: &V| match v {
                        V::Text(s) => s.clone(),
                        V::Int(n) => n.to_string(),
                        V::Num(n) => n.print(),
                        V::Null => String::new(),
                    };
                    V::Text(format!("{}{}", t(&x), t(&y)))
                }
                "+" | "-" | "*" => match (&x, &y) {
                    (V::Int(p), V::Int(q)) => V::Int(
                        match *op {
                            "+" => p.checked_add(*q),
                            "-" => p.checked_sub(*q),
                            _ => p.checked_mul(*q),
                        }
                        .ok_or_else(|| "overflows".to_string())?,
                    ),
                    _ => {
                        let (p, q) = (
                            as_num(&x).ok_or_else(unsupported)?,
                            as_num(&y).ok_or_else(unsupported)?,
                        );
                        V::Num(
                            match *op {
                                "+" => p.add(&q, false),
                                "-" => p.add(&q, true),
                                _ => p.mul(&q),
                            }
                            .ok_or_else(unsupported)?,
                        )
                    }
                },
                _ => return Err(unsupported()),
            }
        }
        Expr::Func(name, args) => {
            let vals: Vec<V> = args
                .iter()
                .map(|a| eval(a, rec, spec))
                .collect::<std::result::Result<_, _>>()?;
            match *name {
                "lower" | "upper" => match &vals[0] {
                    V::Null => V::Null,
                    // The case of a letter outside ASCII is the database's: its locale decides
                    // (`ß`, a final sigma, a dotted capital I), and obop does not guess it.
                    V::Text(s) if !s.is_ascii() => {
                        return Err(format!(
                            "{name} of text that is not ASCII is computed by PostgreSQL only"
                        ));
                    }
                    V::Text(s) => V::Text(if *name == "lower" {
                        s.to_ascii_lowercase()
                    } else {
                        s.to_ascii_uppercase()
                    }),
                    _ => return Err(unsupported()),
                },
                "coalesce" => vals
                    .into_iter()
                    .find(|v| !matches!(v, V::Null))
                    .unwrap_or(V::Null),
                "nullif" => {
                    let eq = match (&vals[0], &vals[1]) {
                        (V::Text(a), V::Text(b)) => a == b,
                        (V::Int(a), V::Int(b)) => a == b,
                        (a, b) => match (as_num(a), as_num(b)) {
                            (Some(x), Some(y)) => x.compare(&y).is_eq(),
                            _ => false,
                        },
                    };
                    if eq || matches!(vals[0], V::Null) {
                        V::Null
                    } else {
                        vals[0].clone()
                    }
                }
                "abs" => match &vals[0] {
                    V::Null => V::Null,
                    V::Int(n) => V::Int(n.abs()),
                    V::Num(n) => V::Num(n.abs()),
                    V::Text(_) => return Err(unsupported()),
                },
                "round" => {
                    let scale = match vals.get(1) {
                        None => 0,
                        Some(V::Int(s)) => i32::try_from(*s).map_err(|_| unsupported())?,
                        Some(V::Null) => return Ok(V::Null),
                        _ => return Err(unsupported()),
                    };
                    match &vals[0] {
                        V::Null => V::Null,
                        V::Num(n) => V::Num(n.round(scale).ok_or_else(unsupported)?),
                        // `round` of an integer is a double in PostgreSQL: obop does not compute it.
                        _ => return Err(unsupported()),
                    }
                }
                _ => return Err(unsupported()),
            }
        }
        Expr::Extract(..) => return Err(unsupported()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(fields: Vec<TypedField>) -> TypedSpec {
        TypedSpec::new("t_thing", IdType::Text, IdDefault::None, fields, vec![]).unwrap()
    }

    fn rec(v: J) -> Fields {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn the_values_a_column_holds() {
        let s = spec(vec![
            TypedField::new(
                "price",
                PgType::NumericPs {
                    precision: 8,
                    scale: 2,
                },
            ),
            TypedField::new("small", PgType::SmallInt),
            TypedField::new("anyn", PgType::Numeric),
            TypedField::new("note", PgType::Text),
        ]);
        let ok = s
            .write(
                "a",
                None,
                rec(json!({"price": "1.005", "small": 7, "anyn": " 1.50e1 ", "note": "x"})),
                Side::Obop,
            )
            .unwrap();
        assert_eq!(ok["price"], "1.01");
        assert_eq!(ok["anyn"], "15.0");
        for bad in [
            json!({"price": "1000000.00"}),
            json!({"price": 1.5}),
            json!({"small": 40000}),
            json!({"small": 1.5}),
            json!({"small": "1"}),
            json!({"note": 5}),
            json!({"nope": 1}),
            json!({"anyn": "x"}),
        ] {
            let e = s
                .write("a", None, rec(bad.clone()), Side::Obop)
                .unwrap_err();
            assert!(e.starts_with("t_thing a: "), "{e}");
            assert!(
                !e.contains("1000000"),
                "a value must not enter the message: {e}"
            );
        }
        // A JSON null is an absent key.
        let n = s
            .write("a", None, rec(json!({"note": null})), Side::Obop)
            .unwrap();
        assert!(n.is_empty());
    }

    #[test]
    fn defaults_generated_and_not_null() {
        let mut qty = TypedField::new("qty", PgType::Integer);
        qty.not_null = true;
        qty.default = Some(DefaultForm::Literal(json!(1)));
        let mut label = TypedField::new("label", PgType::Text);
        label.generated = Some(Gen::parse("upper(code) || '-' || qty::text").unwrap());
        let code = TypedField::new("code", PgType::Text);
        let s = spec(vec![code, qty, label]);
        let r = s
            .write("a", None, rec(json!({"code": "ab"})), Side::Obop)
            .unwrap();
        assert_eq!(r["qty"], 1);
        assert_eq!(r["label"], "AB-1");
        // The database computes it on PostgreSQL: it is left out.
        let r = s
            .write("a", None, rec(json!({"code": "ab"})), Side::Database)
            .unwrap();
        assert!(r.get("label").is_none());
        // A generated field cannot be written, and an update recomputes it.
        assert!(
            s.write(
                "a",
                None,
                rec(json!({"code": "ab", "label": "x"})),
                Side::Obop
            )
            .is_err()
        );
        let old = s
            .write("a", None, rec(json!({"code": "ab"})), Side::Obop)
            .unwrap();
        let mut next = old.clone();
        next.insert("code".into(), json!("cd"));
        let u = s.write("a", Some(&old), next, Side::Obop).unwrap();
        assert_eq!(u["label"], "CD-1");
        let mut bad = old.clone();
        bad.insert("label".into(), json!("zz"));
        assert!(s.write("a", Some(&old), bad, Side::Obop).is_err());
    }

    #[test]
    fn a_deep_expression_is_refused_and_never_overflows_the_stack() {
        // About a thousand parentheses used to abort the process.
        for n in [20, 47, 48, 49, 200, 1000, 100_000] {
            let nested = format!("{}code{}", "(".repeat(n), ")".repeat(n));
            let r = Gen::parse(&nested);
            assert_eq!(r.is_some(), n <= 47, "{n} levels");
            let minus = format!("{}1", "-".repeat(n));
            assert_eq!(Gen::parse(&minus).is_some(), n <= 47, "{n} minus signs");
            let funcs = format!("{}code{}", "lower(".repeat(n), ")".repeat(n));
            assert_eq!(Gen::parse(&funcs).is_some(), n <= 47, "{n} calls");
        }
        // The length is tested before the text is read.
        assert!(Gen::parse(&format!("code || '{}'", "x".repeat(400))).is_none());
        assert!(Gen::parse(&format!("code || '{}'", "x".repeat(380))).is_some());
    }

    #[test]
    fn the_case_of_text_outside_ascii_is_the_databases() {
        let mut up = TypedField::new("up", PgType::Text);
        up.generated = Some(Gen::parse("upper(code)").unwrap());
        let mut low = TypedField::new("low", PgType::Text);
        low.generated = Some(Gen::parse("lower(code)").unwrap());
        let s = spec(vec![TypedField::new("code", PgType::Text), up, low]);
        let r = s
            .write("a", None, rec(json!({"code": "Ab1"})), Side::Obop)
            .unwrap();
        assert_eq!(
            (r["up"].as_str(), r["low"].as_str()),
            (Some("AB1"), Some("ab1"))
        );
        // `ß`, a final sigma and a dotted capital I have a case that the locale of the database
        // decides: obop does not guess it, and the record is refused on a backend without one.
        for text in ["ß", "ΑΣ", "İ", "é"] {
            let e = s
                .write("a", None, rec(json!({ "code": text })), Side::Obop)
                .expect_err(text);
            assert!(e.contains("PostgreSQL only"), "{e}");
        }
        assert!(
            s.write("a", None, rec(json!({"code": "é"})), Side::Database)
                .is_ok()
        );
    }

    #[test]
    fn a_replace_leaves_a_computed_column_to_the_database() {
        let mut label = TypedField::new("label", PgType::Text);
        label.not_null = true;
        label.generated = Some(Gen::parse("upper(code)").unwrap());
        let s = spec(vec![TypedField::new("code", PgType::Text), label]);
        let old = rec(json!({"code": "a", "label": "A"}));
        // A full replace that does not carry the generated column: the database keeps it.
        assert!(
            s.write("1", Some(&old), rec(json!({"code": "b"})), Side::Database)
                .is_ok()
        );
        // A create without it is the database's too; a create on obop's side computes it.
        assert!(
            s.write("1", None, rec(json!({"code": "b"})), Side::Database)
                .is_ok()
        );
        let r = s
            .write("1", Some(&old), rec(json!({"code": "b"})), Side::Obop)
            .unwrap();
        assert_eq!(r["label"], "B");
    }

    #[test]
    fn a_registry_never_draws_an_id_twice() {
        let reg = Registry::default();
        let mut s = spec(vec![]);
        s.id_type = IdType::BigInt;
        s.id_default = IdDefault::Sequence;
        reg.set(s);
        let none = || std::iter::empty::<&str>();
        // Nothing is stored between the draws, as in a unit that has not written yet.
        let a = reg.draw("t_thing", none()).unwrap();
        let b = reg.draw("t_thing", none()).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("1", "2"));
        // The largest stored id and the last drawn one both count.
        assert_eq!(reg.draw("t_thing", ["10", "9"].into_iter()).unwrap(), "11");
        assert_eq!(reg.draw("t_thing", ["10"].into_iter()).unwrap(), "12");
        assert_eq!(reg.draw("t_other", none()), None);
    }

    #[test]
    fn the_generated_grammar_is_closed() {
        for ok in [
            "a + b * 2",
            "round(a, 2)",
            "coalesce(a, 0)",
            "a::text || 'x'",
            "extract(year FROM d)",
            "md5(t)",
            "nullif(a, 0)",
            "-a",
        ] {
            assert!(Gen::parse(ok).is_some(), "{ok}");
        }
        for bad in [
            "a; drop table x",
            "now()",
            "pg_sleep(1)",
            "a +",
            "(a",
            "extract(century FROM d)",
            "a::jsonb",
            "select 1",
            "a.b",
        ] {
            assert!(Gen::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(Gen::parse("a+b*2").unwrap().sql(), "(\"a\" + (\"b\" * 2))");
    }

    #[test]
    fn declarations_are_checked() {
        let f = |n: &str| TypedField::new(n, PgType::Text);
        assert!(TypedSpec::new("obop_x", IdType::Text, IdDefault::None, vec![], vec![]).is_err());
        assert!(TypedSpec::new("m", IdType::Text, IdDefault::Sequence, vec![], vec![]).is_err());
        assert!(
            TypedSpec::new(
                "m",
                IdType::Text,
                IdDefault::None,
                vec![f("a"), f("a")],
                vec![]
            )
            .is_err()
        );
        assert!(
            TypedSpec::new(
                "m",
                IdType::Text,
                IdDefault::None,
                vec![f("obop_seq")],
                vec![]
            )
            .is_err()
        );
        assert!(TypedSpec::new("m", IdType::Text, IdDefault::None, vec![f("id")], vec![]).is_err());
        let mut g = f("g");
        g.generated = Gen::parse("g || 'x'");
        assert!(TypedSpec::new("m", IdType::Text, IdDefault::None, vec![g], vec![]).is_err());
        let e = TypedField::new("e", PgType::Enum("nope".into()));
        assert!(TypedSpec::new("m", IdType::Text, IdDefault::None, vec![e], vec![]).is_err());
        assert!(
            TypedSpec::new(
                "order",
                IdType::Text,
                IdDefault::None,
                vec![f("user")],
                vec![]
            )
            .is_ok()
        );
    }

    #[test]
    fn ids_are_the_text_postgresql_prints() {
        let u = TypedSpec::new("m", IdType::Uuid, IdDefault::Uuid, vec![], vec![]).unwrap();
        assert_eq!(
            u.canon_id("A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11").unwrap(),
            "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"
        );
        assert!(u.canon_id("nope").is_err());
        let b = TypedSpec::new("m", IdType::SmallInt, IdDefault::Sequence, vec![], vec![]).unwrap();
        assert_eq!(b.canon_id(" +007 ").unwrap(), "7");
        assert!(b.canon_id("40000").is_err());
        assert!(b.canon_id("1.5").is_err());
        let v = random_uuid();
        assert_eq!(uuid_canonical(&v).unwrap(), v);
        assert_eq!(&v[14..15], "4");
    }
}
