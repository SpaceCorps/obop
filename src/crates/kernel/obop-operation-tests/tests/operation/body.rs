use obop_operation::{Declaration, Operation, Why, decimal_number, read_decimal};
use serde_json::{Value, json};

use crate::support::{bytes, declaration, good_body, operation};

fn refusal(body: &Value) -> (String, Why) {
    let refused = operation()
        .check_body(&bytes(body))
        .expect_err("the body is refused");
    (refused.at, refused.why)
}

fn with(pointer: &str, value: Value) -> Value {
    let mut body = good_body();
    *body.pointer_mut(pointer).expect("the place exists") = value;
    body
}

#[test]
fn a_body_of_declared_keys_passes() {
    let value = operation()
        .check_body(&bytes(&good_body()))
        .expect("declared");
    assert_eq!(value, good_body());
}

#[test]
fn a_key_that_is_not_declared_is_refused_at_any_depth() {
    let mut top = good_body();
    top["Recipient"] = json!("someone@example.test");
    assert_eq!(refusal(&top), ("body".into(), Why::Undeclared));
    let mut row = good_body();
    row["Rows"][0]["Discount"] = json!(1);
    assert_eq!(refusal(&row), ("Rows[]".into(), Why::Undeclared));
}

#[test]
fn a_wrong_type_is_refused() {
    for (pointer, value) in [
        ("/Customer", json!("7")),
        ("/Customer", json!(7.5)),
        ("/Customer", Value::Null),
        ("/Date", json!(20270105)),
        ("/Rows", json!({})),
        ("/Rows/0", json!([])),
        ("/Rows/0/Price", json!("99.50")),
    ] {
        assert_eq!(
            refusal(&with(pointer, value.clone())).1,
            Why::WrongType,
            "{value}"
        );
    }
    let mut strict = good_body();
    strict["Strict"] = json!("true");
    assert_eq!(refusal(&strict), ("Strict".into(), Why::WrongType));
    let mut language = good_body();
    language["Language"] = json!({"a": 1});
    assert_eq!(refusal(&language), ("Language".into(), Why::WrongType));
}

#[test]
fn a_value_over_its_limit_is_refused() {
    let mut subject = good_body();
    subject["Subject"] = json!("abcdef");
    assert_eq!(refusal(&subject), ("Subject".into(), Why::TooLong));
    let mut description = good_body();
    description["Rows"][0]["Description"] = json!("abcdefghijk");
    assert_eq!(
        refusal(&description),
        ("Rows[].Description".into(), Why::TooLong)
    );
    assert_eq!(refusal(&with("/Customer", json!(1000))).1, Why::OutOfRange);
    assert_eq!(
        refusal(&with("/Rows/0/Price", json!(1.005))).1,
        Why::OutOfRange
    );
    assert_eq!(
        refusal(&with("/Rows/0/Price", json!(20_000_000))).1,
        Why::OutOfRange
    );
    let row = good_body()["Rows"][0].clone();
    assert_eq!(
        refusal(&with("/Rows", json!([row, row, row]))),
        ("Rows".into(), Why::TooMany)
    );
    assert_eq!(
        refusal(&with("/Rows", json!([]))),
        ("Rows".into(), Why::TooFew)
    );
}

#[test]
fn a_missing_key_and_a_day_that_does_not_exist_are_refused() {
    let mut missing = good_body();
    missing.as_object_mut().expect("an object").remove("Date");
    assert_eq!(refusal(&missing), ("Date".into(), Why::Missing));
    for date in ["2027-02-29", "2027-13-01", "2027-1-05", "2027-01-05T00:00"] {
        assert_eq!(
            refusal(&with("/Date", json!(date))).1,
            Why::OutOfRange,
            "{date}"
        );
    }
    assert!(
        operation()
            .check_body(&bytes(&with("/Date", json!("2028-02-29"))))
            .is_ok()
    );
}

#[test]
fn a_line_takes_no_control_character_and_a_text_only_line_breaks_and_tabs() {
    let mut subject = good_body();
    subject["Subject"] = json!("a\r\nb");
    assert_eq!(refusal(&subject), ("Subject".into(), Why::OutOfRange));
    let mut text = good_body();
    text["Rows"][0]["Description"] = json!("a\n\tb");
    assert!(operation().check_body(&bytes(&text)).is_ok());
    text["Rows"][0]["Description"] = json!("a\u{0}b");
    assert_eq!(refusal(&text).1, Why::OutOfRange);
}

#[test]
fn only_the_compact_json_of_a_body_passes() {
    let repeated = br#"{"Customer":1,"Customer":7,"Date":"2027-01-05","Rows":[{"Price":1,"Quantity":1,"Vat":25}]}"#;
    let spaced =
        br#"{"Customer": 7,"Date":"2027-01-05","Rows":[{"Price":1,"Quantity":1,"Vat":25}]}"#;
    let trailing =
        br#"{"Customer":7,"Date":"2027-01-05","Rows":[{"Price":1,"Quantity":1,"Vat":25}]}{}"#;
    for body in [&repeated[..], &spaced[..], &trailing[..], b"", b"not json"] {
        let refused = operation().check_body(body).expect_err("refused");
        assert_eq!(refused.why, Why::NotCanonical);
    }
}

#[test]
fn an_operation_states_how_much_it_may_send() {
    let small = Operation::declare(Declaration {
        max_request: 20,
        ..declaration()
    })
    .expect("well formed");
    let refused = small
        .check_body(&bytes(&good_body()))
        .expect_err("too large");
    assert_eq!(refused.why, Why::TooLarge);
}

#[test]
fn a_call_without_a_body_takes_no_bytes() {
    let none = Operation::declare(Declaration {
        body: Vec::new(),
        amount: obop_operation::AmountRule::Free,
        ..declaration()
    })
    .expect("well formed");
    assert!(none.check_body(b"").is_ok());
    assert_eq!(
        none.check_body(b"{}").expect_err("refused").why,
        Why::Undeclared
    );
}

#[test]
fn a_refusal_names_the_place_and_never_the_value() {
    let refused = operation()
        .check_body(&bytes(&with("/Date", json!("secret-words"))))
        .expect_err("refused");
    assert_eq!(refused.to_string(), "Date is out of range");
}

#[test]
fn every_place_of_the_body_is_listed_with_its_class() {
    let paths: Vec<String> = operation()
        .body_paths()
        .into_iter()
        .map(|(path, class)| format!("{path} {class}"))
        .collect();
    assert_eq!(
        paths,
        [
            "Customer internal",
            "Date none",
            "Subject financial",
            "Strict none",
            "Language none",
            "Rows[].Quantity financial",
            "Rows[].Price financial",
            "Rows[].Vat financial",
            "Rows[].Description financial",
        ]
    );
}

#[test]
fn the_amount_for_the_caps_is_rounded_up_and_counts_every_row_as_positive() {
    let operation = operation();
    assert_eq!(operation.amount_bound(&good_body()), Some(24_875));
    let body = with(
        "/Rows",
        json!([
            {"Quantity": 1, "Price": 100, "Vat": 25},
            {"Quantity": -1, "Price": 0.01, "Vat": 25},
        ]),
    );
    assert_eq!(operation.amount_bound(&body), Some(12_502));
}

#[test]
fn numbers_are_held_exactly() {
    let number = |value: Value| match value {
        Value::Number(number) => number,
        other => panic!("not a number: {other}"),
    };
    assert_eq!(read_decimal(&number(json!(12.5)), 2), Some(1250));
    assert_eq!(read_decimal(&number(json!(-0.07)), 2), Some(-7));
    assert_eq!(read_decimal(&number(json!(100)), 2), Some(10_000));
    assert_eq!(read_decimal(&number(json!(1e3)), 2), Some(100_000));
    assert_eq!(read_decimal(&number(json!(0.001)), 2), None);
    assert_eq!(read_decimal(&number(json!(1e15)), 2), None);
    for units in [0, 1, -1, 7, 10, 1999, 100_000_000_001, -99_999_999_999] {
        let written = decimal_number(units, 2).expect("in range");
        assert_eq!(read_decimal(&written, 2), Some(units), "{written}");
        let again: Value = serde_json::from_str(&written.to_string()).expect("json");
        assert_eq!(again.to_string(), written.to_string());
    }
}
