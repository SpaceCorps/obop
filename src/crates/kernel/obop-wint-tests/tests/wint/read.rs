use obop_wint::{
    Stop, accounting_done_until, company, customer, invoice, invoice_list, mail_options,
};
use serde_json::{Value, json};

use crate::support::{bytes, invoice_json, mail_json};

fn without(value: &Value, pointer: &str, name: &str) -> Vec<u8> {
    let mut value = value.clone();
    value
        .pointer_mut(pointer)
        .and_then(Value::as_object_mut)
        .expect("an object")
        .remove(name);
    bytes(&value)
}

#[test]
fn a_company_and_a_customer_are_read() {
    let answer = json!({"Id": 9, "OrganizationNumber": "000000-0000", "Name": "Example"});
    let read = company(&bytes(&answer)).expect("readable");
    assert_eq!(
        (read.id, read.organisation_number.as_str()),
        (9, "000000-0000")
    );
    for name in ["Id", "OrganizationNumber", "Name"] {
        assert_eq!(
            company(&without(&answer, "", name)),
            Err(Stop::Unreadable(name))
        );
    }
    let answer = json!({"Id": 77, "Name": "Example Customer"});
    assert_eq!(
        customer(&bytes(&answer), 77).expect("readable").name,
        "Example Customer"
    );
    assert_eq!(
        customer(&bytes(&answer), 78),
        Err(Stop::Differs("customer"))
    );
}

#[test]
fn the_books_close_date_is_a_date_or_nothing() {
    assert_eq!(accounting_done_until(b"null"), Ok(None));
    for answer in ["\"2026-12-31\"", "\"2026-12-31T00:00:00\""] {
        assert_eq!(
            accounting_done_until(answer.as_bytes()),
            Ok(Some("2026-12-31".into())),
            "{answer}"
        );
    }
    for answer in ["", "0", "{}", "\"yesterday\"", "\"2026-12-31 00:00\""] {
        assert!(
            accounting_done_until(answer.as_bytes()).is_err(),
            "{answer}"
        );
    }
}

#[test]
fn an_invoice_missing_a_part_is_not_read() {
    for name in [
        "Id",
        "CustomerId",
        "PostingDate",
        "NetAmount",
        "TotalAmount",
        "Status",
    ] {
        assert_eq!(
            invoice(&without(&invoice_json(), "", name), 500),
            Err(Stop::Unreadable(name))
        );
    }
    let mut odd = invoice_json();
    odd["TotalAmount"] = json!(248.755);
    assert_eq!(
        invoice(&bytes(&odd), 500),
        Err(Stop::Unreadable("TotalAmount"))
    );
    assert_eq!(
        invoice(&bytes(&invoice_json()), 501),
        Err(Stop::Differs("invoice"))
    );
}

#[test]
fn a_currency_may_be_missing_from_an_invoice_but_not_of_another_shape() {
    let missing = invoice(&without(&invoice_json(), "", "Currency"), 500).expect("readable");
    assert_eq!(missing.currency, None);
    let mut odd = invoice_json();
    odd["Currency"] = json!({"Code": "SEK"});
    assert_eq!(
        invoice(&bytes(&odd), 500),
        Err(Stop::Unreadable("Currency"))
    );
}

#[test]
fn the_list_is_a_bare_array_and_never_one_page_of_an_envelope() {
    let list = json!([invoice_json(), invoice_json()]);
    assert_eq!(invoice_list(&bytes(&list)).expect("readable").len(), 2);
    assert_eq!(invoice_list(b"[]").expect("readable").len(), 0);
    for answer in [json!({"Items": []}), json!(null), json!([{}])] {
        assert!(invoice_list(&bytes(&answer)).is_err(), "{answer}");
    }
}

#[test]
fn mail_options_missing_a_part_are_not_read() {
    for (pointer, name) in [
        ("", "To"),
        ("", "From"),
        ("", "Subject"),
        ("", "Message"),
        ("", "Version"),
        ("/To", "Type"),
        ("/To", "Address"),
        ("/From", "Type"),
        ("/From", "Name"),
        ("/From", "Address"),
    ] {
        assert_eq!(
            mail_options(&without(&mail_json(), pointer, name)),
            Err(Stop::Unreadable(name)),
            "{pointer}/{name}"
        );
    }
}
