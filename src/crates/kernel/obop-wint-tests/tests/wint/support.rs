//! A made-up company, customer and invoice, and made-up values for what is not yet known
//! about Wint.

use obop_wint::{Code, Customer, Facts, Invoice, Row, Settings, Source};
use serde_json::{Value, json};

pub fn facts() -> Facts {
    Facts {
        cancelled: Some(Code::Number(5)),
        not_sent: Some(Code::Number(1)),
        sent: Some(Code::Number(2)),
        email: Some(Code::Word("Email".into())),
    }
}

pub fn customer() -> Customer {
    Customer {
        id: 77,
        name: "Example Customer".into(),
    }
}

pub fn source() -> Source {
    Source {
        reference: "inv-0001".into(),
        credit_note: false,
        currency: "SEK".into(),
        issue_date: "2027-01-05".into(),
        due_date: "2027-02-04".into(),
        notes: Some("Thank you".into()),
        customer_reference: None,
        vat_percent: 2500,
        rows: vec![Row {
            description: "Work".into(),
            quantity: 20_000,
            unit_price: 9950,
        }],
        net: 19_900,
        total: 24_875,
    }
}

pub fn settings() -> Settings {
    Settings {
        article_id: 3,
        unit_id: 4,
        unit_name: "h".into(),
        language: Code::Word("sv".into()),
        currencies: vec![("SEK".into(), Code::Word("SEK".into()))],
    }
}

/// An invoice as Wint might answer it.
pub fn invoice_json() -> Value {
    json!({
        "Id": 500,
        "CustomerId": 77,
        "PostingDate": "2027-01-05T00:00:00",
        "NetAmount": 199.0,
        "TotalAmount": 248.75,
        "Status": 1,
        "Currency": "SEK",
        "ExternalInvoiceReferences": ["inv-0001"],
    })
}

pub fn read_invoice(value: &Value) -> Invoice {
    obop_wint::invoice(&bytes(value), 500).expect("readable")
}

pub fn mail_json() -> Value {
    json!({
        "To": {"Type": 1, "Address": "billing@example.test"},
        "From": {"Type": 2, "Name": "Example Books", "Address": "books@example.test"},
        "Subject": "Invoice 12",
        "Message": "Hello,\nhere is the invoice.",
        "Version": 3,
    })
}

pub fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("a value serialises")
}

pub fn value(body: &[u8]) -> Value {
    serde_json::from_slice(body).expect("the body is JSON")
}
