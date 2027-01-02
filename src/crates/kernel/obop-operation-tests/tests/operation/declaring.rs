use obop_operation::{
    AmountRule, Call, Declaration, Field, Kind, Method, Operation, Proof, REQUEST_CEILING, Shape,
    Why, set_hash,
};
use obop_types::DataClass;

use crate::support::{declaration, operation};

fn refused(declaration: Declaration) -> (String, Why) {
    let refused = Operation::declare(declaration).expect_err("refused");
    (refused.at, refused.why)
}

#[test]
fn a_declaration_that_is_not_well_formed_is_refused() {
    let cases: Vec<(&str, Declaration)> = vec![
        (
            "id",
            Declaration {
                id: "Note Create".into(),
                ..declaration()
            },
        ),
        (
            "host",
            Declaration {
                host: "https://api.example.test".into(),
                ..declaration()
            },
        ),
        (
            "host",
            Declaration {
                host: "*.example.test".into(),
                ..declaration()
            },
        ),
        (
            "host",
            Declaration {
                host: "api.example.test:443".into(),
                ..declaration()
            },
        ),
        (
            "host",
            Declaration {
                host: "127.0.0.1".into(),
                ..declaration()
            },
        ),
        (
            "host",
            Declaration {
                host: "localhost".into(),
                ..declaration()
            },
        ),
        (
            "path",
            Declaration {
                call: Call::post("/api/*"),
                ..declaration()
            },
        ),
        (
            "call",
            Declaration {
                call: Call::get("/api/Note"),
                ..declaration()
            },
        ),
        (
            "path",
            Declaration {
                reads: vec![Call::get("/api/../x")],
                ..declaration()
            },
        ),
        (
            "reads",
            Declaration {
                reads: vec![Call::post("/api/x")],
                ..declaration()
            },
        ),
        (
            "reads",
            Declaration {
                reconcile: Call::new(Method::Delete, "/api/x"),
                ..declaration()
            },
        ),
        (
            "max_request",
            Declaration {
                max_request: 0,
                ..declaration()
            },
        ),
        (
            "max_request",
            Declaration {
                max_request: REQUEST_CEILING + 1,
                ..declaration()
            },
        ),
        (
            "proof",
            Declaration {
                proof: Proof::Id {
                    field: String::new(),
                },
                ..declaration()
            },
        ),
    ];
    for (at, declaration) in cases {
        assert_eq!(refused(declaration), (at.into(), Why::BadDeclaration));
    }
}

#[test]
fn a_status_that_may_follow_done_work_cannot_be_declared_a_refusal() {
    for status in [200, 302, 408, 409, 500, 503] {
        let declaration = Declaration {
            also_released: vec![status],
            ..declaration()
        };
        assert_eq!(refused(declaration).0, "also_released", "{status}");
    }
}

#[test]
fn a_body_declaration_has_names_once_and_lists_with_limits() {
    let text = || Shape::Value {
        kind: Kind::Line { max_chars: 5 },
        class: DataClass::None,
    };
    let bad = [
        vec![Field::new("a", text()), Field::new("a", text())],
        vec![Field::new("a.b", text())],
        vec![Field::new("*", text())],
        vec![Field::new("", text())],
        vec![Field::object("a", Vec::new())],
        vec![Field::list_of("a", 0, 0, text())],
        vec![Field::list_of("a", 2, 1, text())],
        vec![Field::list_of("a", 0, 100_000, text())],
    ];
    for body in bad {
        let declaration = Declaration {
            body,
            amount: AmountRule::Free,
            ..declaration()
        };
        assert_eq!(refused(declaration).0, "body");
    }
}

#[test]
fn a_rows_rule_names_required_decimals_of_a_list() {
    for (list, price) in [
        ("Lines", "Price"),
        ("Rows", "Description"),
        ("Customer", "Price"),
    ] {
        let declaration = Declaration {
            amount: AmountRule::Rows {
                list: list.into(),
                quantity: "Quantity".into(),
                price: price.into(),
                vat_percent: "Vat".into(),
            },
            ..declaration()
        };
        assert_eq!(refused(declaration).0, "amount", "{list} {price}");
    }
}

#[test]
fn the_hash_ignores_words_and_order_and_sees_everything_else() {
    let hash_of = |declaration: Declaration| {
        let operation = Operation::declare(declaration).expect("well formed");
        set_hash(&[&operation])
    };
    let base = hash_of(declaration());
    assert_eq!(base.len(), 64);

    let mut reworded = declaration();
    reworded.label = "Make a note".into();
    reworded.description = "Other words.".into();
    assert_eq!(hash_of(reworded), base);

    let mut reordered = declaration();
    reordered.body.reverse();
    assert_eq!(hash_of(reordered), base);

    let changes: Vec<fn(&mut Declaration)> = vec![
        |d| d.id = "note.make".into(),
        |d| d.host = "api2.example.test".into(),
        |d| d.call = Call::post("/api/Notes"),
        |d| d.call.method = Method::Put,
        |d| d.call.query.push("x".into()),
        |d| d.body[0].required = false,
        |d| d.body[0].name = "Client".into(),
        |d| {
            d.body[0].shape = Shape::Value {
                kind: Kind::Integer { min: 1, max: 999 },
                class: DataClass::None,
            }
        },
        |d| {
            d.body[2].shape = Shape::Value {
                kind: Kind::Line { max_chars: 6 },
                class: DataClass::Financial,
            }
        },
        |d| {
            d.body.pop();
            d.amount = AmountRule::Free;
        },
        |d| d.max_request -= 1,
        |d| d.reads.clear(),
        |d| d.proof = Proof::Status,
        |d| d.also_released.push(422),
        |d| d.reconcile = Call::get("/api/Note/All"),
        |d| d.amount = AmountRule::Read,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut changed = declaration();
        change(&mut changed);
        assert_ne!(hash_of(changed), base, "change {index}");
    }

    let second = Operation::declare(Declaration {
        id: "note.send".into(),
        ..declaration()
    })
    .expect("well formed");
    let first = operation();
    assert_eq!(set_hash(&[&first, &second]), set_hash(&[&second, &first]));
    assert_ne!(set_hash(&[&first, &second]), set_hash(&[&first]));
}

#[test]
fn a_host_is_a_name_and_not_an_address_however_written_or_this_machine() {
    for host in [
        "0x7f.0.0.1",
        "127.0.0.0x1",
        "0177.0.0.1",
        "api.example.1com",
        "a.localhost",
        "localhost.localdomain",
    ] {
        let declaration = Declaration {
            host: host.into(),
            ..declaration()
        };
        assert_eq!(
            refused(declaration),
            ("host".into(), Why::BadDeclaration),
            "{host}"
        );
    }
    for host in [
        "api.example.test",
        "1.example.test",
        "localhost-1.example.xn--p1ai",
    ] {
        let declaration = Declaration {
            host: host.into(),
            ..declaration()
        };
        assert!(Operation::declare(declaration).is_ok(), "{host}");
    }
}
