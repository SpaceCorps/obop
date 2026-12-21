//! Query layout and row-to-document expressions for typed PostgreSQL tables.

use crate::Result;
use crate::keyexpr::{self, Slot};
use crate::pg_sql::{Layout, Layouts};
use crate::spec::{Col, Ident};
use crate::typed::{IdType, PgType, TypedField, TypedSpec};
use std::collections::BTreeMap;
use std::sync::Arc;

pub fn q(name: &str) -> String {
    // The names were validated as `[a-z0-9_]{1,64}` when the spec was made.
    debug_assert!(crate::ident(name).is_ok(), "{name}");
    format!("\"{name}\"")
}

pub fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

// ---- the document of a row ---------------------------------------------------------------------

/// The JSON value the document holds for the column `c` of type `ty` (never `NULL`: the caller
/// leaves out the key of a NULL column).
pub fn to_doc_value(ty: &PgType, c: &str) -> String {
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
pub fn doc_expr(spec: &TypedSpec, a: &str) -> String {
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

// ---- the layout of the emitter -----------------------------------------------------------------

/// The typed layout of one model: the second implementation of [`Layout`].
struct TypedLayout {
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
pub struct PgLayouts {
    typed: BTreeMap<String, TypedLayout>,
}

impl PgLayouts {
    pub fn new(specs: Vec<Arc<TypedSpec>>) -> PgLayouts {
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
