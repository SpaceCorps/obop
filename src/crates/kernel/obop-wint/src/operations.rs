//! Wint's calls: the reads by purpose and the two writes.

use obop_operation::{
    AmountRule, Call, Constant, DEFAULT_MAX_REQUEST, Declaration, Field, Kind, Operation, Proof,
    Refusal, Shape,
};
use obop_types::DataClass;

use crate::facts::{Facts, HOST};
use crate::stop::Stop;

/// The read calls, each written once.
pub mod reads {
    use obop_operation::Call;

    pub fn company() -> Call {
        Call::get("/api/Company")
    }

    pub fn accounting_done_until() -> Call {
        Call::get("/api/Account/AccountingDoneUntil")
    }

    pub fn customer() -> Call {
        Call::get("/api/Customer/{id}")
    }

    pub fn invoice_list() -> Call {
        Call::get("/api/Invoice/List")
    }

    pub fn invoice() -> Call {
        Call::get("/api/Invoice/{id}")
    }

    pub fn mail_options() -> Call {
        Call::get("/api/Invoice/DefaultMailOptions/{id}").with_query("CustomerId")
    }
}

/// The reads a session of Wint may make for one purpose. All are `GET` (D130 decision 3).
#[derive(Debug, Clone)]
pub struct ReadPurpose {
    pub id: &'static str,
    pub description: &'static str,
    pub calls: Vec<Call>,
}

pub fn read_purposes() -> Vec<ReadPurpose> {
    vec![
        ReadPurpose {
            id: "check",
            description: "Which company the key belongs to and how far its books are closed",
            calls: vec![reads::company(), reads::accounting_done_until()],
        },
        ReadPurpose {
            id: "draft",
            description: "What is looked up before and after a draft invoice is made",
            calls: vec![
                reads::company(),
                reads::customer(),
                reads::invoice_list(),
                reads::invoice(),
            ],
        },
        ReadPurpose {
            id: "send",
            description: "What is looked up before and after an invoice is sent",
            calls: vec![reads::company(), reads::invoice(), reads::mail_options()],
        },
    ]
}

fn value(name: &str, kind: Kind, class: DataClass) -> Field {
    Field::value(name, kind, class)
}

fn whole(name: &str) -> Field {
    value(
        name,
        Kind::Integer {
            min: 1,
            max: i64::MAX,
        },
        DataClass::Internal,
    )
}

fn line(name: &str, max_chars: usize, class: DataClass) -> Field {
    value(name, Kind::Line { max_chars }, class)
}

fn code(name: &str) -> Field {
    value(name, Kind::Code, DataClass::None)
}

fn date(name: &str) -> Field {
    value(name, Kind::Date, DataClass::None)
}

fn fixed(name: &str, constant: Constant) -> Field {
    value(name, Kind::Fixed(constant), DataClass::None)
}

/// Makes one invoice as a draft.
pub fn draft_create() -> Result<Operation, Refusal> {
    // Up to ten million whole units of anything, either way.
    let money = |name: &str, decimals: u8, limit: i64| {
        value(
            name,
            Kind::Decimal {
                decimals,
                min: -limit,
                max: limit,
            },
            DataClass::Financial,
        )
    };
    let row = Shape::Object(vec![
        whole("ArticleId"),
        Field::object("Unit", vec![whole("Id"), line("Name", 40, DataClass::None)]),
        money("Quantity", 4, 100_000_000_000),
        value(
            "Description",
            Kind::Text { max_chars: 500 },
            DataClass::Financial,
        ),
        money("UnitPrice", 2, 1_000_000_000),
        value(
            "Vat",
            Kind::Decimal {
                decimals: 2,
                min: 0,
                max: 10_000,
            },
            DataClass::None,
        ),
    ]);
    Operation::declare(Declaration {
        id: "draft.create".into(),
        label: "Create a draft invoice in Wint".into(),
        description: "Makes the invoice in Wint without sending it.".into(),
        host: HOST.into(),
        call: Call::post("/api/Invoice"),
        body: vec![
            whole("CustomerId"),
            code("Currency"),
            code("Language"),
            date("PostingDate"),
            date("DeliveryDate"),
            date("DueDate"),
            value(
                "Notes",
                Kind::Text { max_chars: 1000 },
                DataClass::Financial,
            )
            .optional(),
            line("CustomerReference", 100, DataClass::Internal).optional(),
            Field::list_of(
                "ExternalInvoiceReferences",
                1,
                1,
                Shape::Value {
                    kind: Kind::Line { max_chars: 64 },
                    class: DataClass::None,
                },
            ),
            // Wint checks the draft in full, and the operation states that it must.
            fixed("UseStrictValidation", Constant::Boolean(true)),
            Field::list_of("Rows", 1, 100, row),
        ],
        max_request: DEFAULT_MAX_REQUEST,
        reads: vec![reads::company(), reads::customer(), reads::invoice_list()],
        proof: Proof::Id { field: "Id".into() },
        also_released: Vec::new(),
        reconcile: reads::invoice_list(),
        amount: AmountRule::Rows {
            list: "Rows".into(),
            quantity: "Quantity".into(),
            price: "UnitPrice".into(),
            vat_percent: "Vat".into(),
        },
    })
}

/// Sends one invoice by e-mail, to the recipient and with the words Wint itself proposes. The
/// method is a value the declaration states, so there is none while the value that means e-mail
/// is unknown.
pub fn invoice_send(facts: &Facts) -> Result<Operation, Stop> {
    let email = facts
        .email
        .as_ref()
        .ok_or(Stop::Unconfirmed("the send method for e-mail"))?;
    let address = |name: &str| line(name, 254, DataClass::Internal);
    Ok(Operation::declare(Declaration {
        id: "invoice.send".into(),
        label: "Send an invoice from Wint".into(),
        description: "Has Wint send the invoice by e-mail.".into(),
        host: HOST.into(),
        call: Call::post("/api/Invoice/Send/{id}"),
        body: vec![
            fixed("InvoiceSendMethod", email.constant()),
            Field::object(
                "MailOptions",
                vec![
                    Field::object("To", vec![code("Type"), address("Address")]),
                    Field::object(
                        "From",
                        vec![
                            code("Type"),
                            line("Name", 200, DataClass::Internal),
                            address("Address"),
                        ],
                    ),
                    line("Subject", 300, DataClass::Financial),
                    value(
                        "Message",
                        Kind::Text { max_chars: 10_000 },
                        DataClass::Financial,
                    ),
                    code("Version"),
                ],
            ),
        ],
        max_request: DEFAULT_MAX_REQUEST,
        reads: vec![reads::company(), reads::invoice(), reads::mail_options()],
        proof: Proof::Status,
        also_released: Vec::new(),
        reconcile: reads::invoice(),
        amount: AmountRule::Read,
    })?)
}
