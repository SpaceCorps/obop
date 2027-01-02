//! A made-up write at a made-up host.

use obop_operation::{
    AmountRule, Call, DEFAULT_MAX_REQUEST, Declaration, Field, Kind, Operation, Proof, Shape,
};
use obop_types::DataClass;
use serde_json::{Value, json};

pub fn declaration() -> Declaration {
    let money = |name: &str, decimals: u8| {
        Field::value(
            name,
            Kind::Decimal {
                decimals,
                min: -1_000_000_000,
                max: 1_000_000_000,
            },
            DataClass::Financial,
        )
    };
    let row = Shape::Object(vec![
        money("Quantity", 3),
        money("Price", 2),
        money("Vat", 2),
        Field::value(
            "Description",
            Kind::Text { max_chars: 10 },
            DataClass::Financial,
        )
        .optional(),
    ]);
    Declaration {
        id: "note.create".into(),
        label: "Create a note".into(),
        description: "Creates one note.".into(),
        host: "api.example.test".into(),
        call: Call::post("/api/Note"),
        body: vec![
            Field::value(
                "Customer",
                Kind::Integer { min: 1, max: 999 },
                DataClass::Internal,
            ),
            Field::value("Date", Kind::Date, DataClass::None),
            Field::value("Subject", Kind::Line { max_chars: 5 }, DataClass::Financial).optional(),
            Field::value("Strict", Kind::Boolean, DataClass::None).optional(),
            Field::value("Language", Kind::Code, DataClass::None).optional(),
            Field::list_of("Rows", 1, 2, row),
        ],
        max_request: DEFAULT_MAX_REQUEST,
        reads: vec![Call::get("/api/Customer/{id}")],
        proof: Proof::Id { field: "Id".into() },
        also_released: Vec::new(),
        reconcile: Call::get("/api/Note/List"),
        amount: AmountRule::Rows {
            list: "Rows".into(),
            quantity: "Quantity".into(),
            price: "Price".into(),
            vat_percent: "Vat".into(),
        },
    }
}

pub fn operation() -> Operation {
    Operation::declare(declaration()).expect("the made-up operation is well formed")
}

pub fn good_body() -> Value {
    json!({
        "Customer": 7,
        "Date": "2027-01-05",
        "Rows": [{"Quantity": 2, "Price": 99.5, "Vat": 25}],
    })
}

pub fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("a value serialises")
}
