//! Common typed model and data for PostgreSQL round trips and imports.

use crate::typed::{
    DefaultForm, EnumDef, Gen, IdDefault, IdType, Identity, PgType, TypedField, TypedSpec,
};
use crate::{ApplyError, Backend, Fields, Op};
use serde_json::{Value as J, json};

pub(crate) fn fields(v: J) -> Fields {
    match v {
        J::Object(m) => m,
        _ => panic!("an object"),
    }
}

pub(crate) fn field(name: &str, ty: PgType) -> TypedField {
    TypedField::new(name, ty)
}

/// A model with every column type of D104 Decision 3, a `bigserial` key, an identity column, a
/// default of each closed form and two generated columns.
pub(crate) fn everything() -> TypedSpec {
    let mut code = field("code", PgType::Text);
    code.collation = Some("C".into());
    code.not_null = true;
    let mut line = field("line", PgType::Integer);
    line.identity = Some(Identity::ByDefault);
    let mut made = field("made_at", PgType::Timestamptz);
    made.default = Some(DefaultForm::Now);
    made.not_null = true;
    let mut on = field("made_on", PgType::Date);
    on.default = Some(DefaultForm::CurrentDate);
    let mut who = field("who", PgType::Uuid);
    who.default = Some(DefaultForm::RandomUuid);
    let mut qty = field("qty", PgType::Integer);
    qty.default = Some(DefaultForm::Literal(json!(1)));
    let mut total = field(
        "total",
        PgType::NumericPs {
            precision: 14,
            scale: 2,
        },
    );
    total.generated = Gen::parse("amount * 2");
    let mut label = field("label", PgType::Text);
    label.generated = Gen::parse("upper(code) || '-' || qty::text");
    TypedSpec::new(
        "t_all",
        IdType::BigInt,
        IdDefault::Sequence,
        vec![
            code,
            field("n_small", PgType::SmallInt),
            qty,
            field("n_big", PgType::BigInt),
            field(
                "amount",
                PgType::NumericPs {
                    precision: 12,
                    scale: 2,
                },
            ),
            field("anyn", PgType::Numeric),
            field("day", PgType::Date),
            field("at", PgType::Timestamptz),
            field("flag", PgType::Boolean),
            field("meta", PgType::Jsonb),
            field("tags", PgType::TextArray),
            field("state", PgType::Enum("t_status".into())),
            field("ref_id", PgType::Uuid),
            line,
            made,
            on,
            who,
            total,
            label,
        ],
        vec![EnumDef {
            name: "t_status".into(),
            labels: vec!["open".into(), "paid".into(), "Zeta".into(), "closed".into()],
        }],
    )
    .expect("a valid spec")
}

pub(crate) fn insert(b: &dyn Backend, model: &str, id: &str, v: J) -> Result<(), ApplyError> {
    b.apply_checked(&[Op::Insert {
        model: model.into(),
        id: id.into(),
        fields: fields(v),
    }])
}

pub(crate) const REF: &str = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";

pub(crate) fn sample() -> J {
    json!({
        "code": "ab",
        "n_small": -32768,
        "n_big": 9223372036854775807i64,
        "amount": "1234567.895",
        "anyn": " 1.50e1 ",
        "day": "2026-02-28",
        "at": "2026-03-29T01:30:00.123456Z",
        "flag": true,
        "meta": {"b": [1, 2, {"c": null}], "a": "x"},
        "tags": ["x", "y z", ""],
        "state": "Zeta",
        "ref_id": REF.to_uppercase(),
    })
}
