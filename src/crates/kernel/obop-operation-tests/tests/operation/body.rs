use obop_operation::{
    Constant, Declaration, Field, Kind, Operation, Why, decimal_number, read_decimal, set_hash,
};
use obop_types::DataClass;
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

/// Unicode's `Default_Ignorable_Code_Point` (DerivedCoreProperties.txt), with the line and
/// paragraph separators (U+2028, U+2029) and the annotation marks (U+FFF9 to U+FFFB). U+FE0F,
/// which asks for an emoji in colour, is among them.
const NOT_DRAWN: [(char, char); 17] = [
    ('\u{ad}', '\u{ad}'),
    ('\u{34f}', '\u{34f}'),
    ('\u{61c}', '\u{61c}'),
    ('\u{115f}', '\u{1160}'),
    ('\u{17b4}', '\u{17b5}'),
    ('\u{180b}', '\u{180f}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{2028}', '\u{202e}'),
    ('\u{2060}', '\u{206f}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{fe00}', '\u{fe0f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{ffa0}', '\u{ffa0}'),
    ('\u{fff0}', '\u{fffb}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0000}', '\u{e0fff}'),
];

#[test]
fn a_character_that_is_not_drawn_or_turns_the_text_is_refused_in_a_line_and_a_text() {
    let operation = operation();
    let refused = |body: &Value| {
        let refusal = operation.check_body(&bytes(body)).err();
        refusal.map(|r| (r.at, r.why))
    };
    let mut subject = good_body();
    let mut described = good_body();
    for hidden in NOT_DRAWN.iter().flat_map(|&(first, last)| first..=last) {
        let text = json!(format!("a{hidden}b"));
        subject["Subject"] = text.clone();
        described["Rows"][0]["Description"] = text;
        for (body, at) in [(&subject, "Subject"), (&described, "Rows[].Description")] {
            assert_eq!(
                refused(body),
                Some((at.to_owned(), Why::OutOfRange)),
                "{hidden:?}"
            );
        }
    }
    // Letters outside ASCII, accents written apart, emoji without a variation selector and
    // what stands next to the ranges above are all drawn.
    for drawn in [
        "Å\u{301} 語 🙂 \u{2764}",
        "\u{ae}\u{350}\u{61b}\u{1161}",
        "\u{17b6}\u{180a}\u{1810}\u{2010}",
        "\u{2070}\u{3165}\u{fe10}\u{ffa1}",
        "\u{fffc}\u{1d172}\u{1d17b}",
    ] {
        described["Rows"][0]["Description"] = json!(drawn);
        assert_eq!(refused(&described), None, "{drawn:?}");
    }
}

#[test]
fn a_stated_value_is_the_only_one_a_body_may_hold() {
    let stating = |constant: Constant| {
        let mut declaration = declaration();
        declaration.body.push(Field::value(
            "Method",
            Kind::Fixed(constant),
            DataClass::None,
        ));
        declaration
    };
    for (constant, stated, others) in [
        (
            Constant::Boolean(true),
            json!(true),
            [json!(false), json!("true"), json!(1)],
        ),
        (
            Constant::Number(2),
            json!(2),
            [json!(999), json!("2"), json!(2.0)],
        ),
        (
            Constant::Word("Email".into()),
            json!("Email"),
            [json!("Post"), json!("email"), json!(null)],
        ),
    ] {
        let operation = Operation::declare(stating(constant)).expect("well formed");
        let mut body = good_body();
        body["Method"] = stated;
        operation
            .check_body(&bytes(&body))
            .expect("the stated value");
        for other in others {
            body["Method"] = other.clone();
            let refused = operation.check_body(&bytes(&body)).expect_err("refused");
            assert_eq!(
                (refused.at.as_str(), refused.why),
                ("Method", Why::NotStated),
                "{other}"
            );
        }
    }
    let hash = |constant| {
        let operation = Operation::declare(stating(constant)).expect("well formed");
        set_hash(&[&operation])
    };
    let hashes = [
        hash(Constant::Boolean(true)),
        hash(Constant::Boolean(false)),
        hash(Constant::Number(1)),
        hash(Constant::Number(2)),
        hash(Constant::Word("1".into())),
        hash(Constant::Word("Email".into())),
    ];
    for (index, one) in hashes.iter().enumerate() {
        assert!(!hashes[index + 1..].contains(one), "hash {index}");
    }
    for word in ["", "two words", &"a".repeat(33)] {
        let refused = Operation::declare(stating(Constant::Word(word.into())));
        assert_eq!(
            refused.expect_err("refused").why,
            Why::BadDeclaration,
            "{word:?}"
        );
    }
}
