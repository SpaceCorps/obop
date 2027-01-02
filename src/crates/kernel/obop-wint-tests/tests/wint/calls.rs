use obop_operation::{Method, Operation, set_hash};
use obop_wint::{Code, Facts, HOST, Stop, draft_create, invoice_send, read_purposes};

use crate::support::facts;

fn operations() -> [Operation; 2] {
    [
        draft_create().expect("well formed"),
        invoice_send(&facts()).expect("well formed"),
    ]
}

/// Whether the purpose `id` may make this request.
fn may(id: &str, method: Method, target: &str) -> bool {
    read_purposes()
        .into_iter()
        .filter(|purpose| purpose.id == id)
        .flat_map(|purpose| purpose.calls)
        .any(|call| call.matches(method, target))
}

#[test]
fn every_purpose_lists_reads_only() {
    let purposes = read_purposes();
    assert_eq!(purposes.len(), 3);
    for purpose in purposes {
        assert!(!purpose.calls.is_empty(), "{}", purpose.id);
        for call in purpose.calls {
            assert_eq!(call.method, Method::Get, "{}", call.path);
            call.check().expect("well formed");
        }
    }
}

#[test]
fn the_reads_the_writes_rest_on_are_declared() {
    for (id, target) in [
        ("check", "/api/Company"),
        ("check", "/api/Account/AccountingDoneUntil"),
        ("draft", "/api/Company"),
        ("draft", "/api/Customer/77"),
        ("draft", "/api/Invoice/List"),
        ("draft", "/api/Invoice/500"),
        ("send", "/api/Company"),
        ("send", "/api/Invoice/500"),
        ("send", "/api/Invoice/DefaultMailOptions/500?CustomerId=77"),
    ] {
        assert!(may(id, Method::Get, target), "{id} {target}");
    }
}

#[test]
fn no_purpose_writes_or_reaches_anything_else() {
    for purpose in read_purposes() {
        for (method, target) in [
            (Method::Post, "/api/Invoice"),
            (Method::Post, "/api/Invoice/Send/500"),
            (Method::Get, "/api/Invoice/Send/500"),
            (Method::Get, "/api/Invoice/CreateCreditInvoice"),
            (Method::Get, "/api/Invoice/CreateCreditInvoice/500"),
            (Method::Get, "/api/Invoice/500/Delete"),
            (Method::Get, "/api/Supplier/1"),
        ] {
            assert!(!may(purpose.id, method, target), "{} {target}", purpose.id);
        }
    }
    assert!(!may("send", Method::Get, "/api/Invoice/List"));
}

#[test]
fn both_writes_go_to_wint_and_nowhere_else() {
    let [create, send] = operations();
    for operation in [&create, &send] {
        assert_eq!(operation.host(), HOST);
        assert_eq!(operation.declaration().call.method, Method::Post);
        assert!(operation.declaration().also_released.is_empty());
    }
    assert_eq!(create.declaration().call.path, "/api/Invoice");
    assert_eq!(send.declaration().call.path, "/api/Invoice/Send/{id}");
    assert_eq!(set_hash(&[&create, &send]), set_hash(&[&send, &create]));
}

#[test]
fn the_send_body_has_the_places_d130_names_and_no_other() {
    let [_, send] = operations();
    let paths: Vec<String> = send
        .body_paths()
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert_eq!(
        paths,
        [
            "InvoiceSendMethod",
            "MailOptions.To.Type",
            "MailOptions.To.Address",
            "MailOptions.From.Type",
            "MailOptions.From.Name",
            "MailOptions.From.Address",
            "MailOptions.Subject",
            "MailOptions.Message",
            "MailOptions.Version",
        ]
    );
}

#[test]
fn the_send_method_is_part_of_what_was_accepted() {
    assert!(matches!(
        invoice_send(&Facts::assumed()),
        Err(Stop::Unconfirmed(_))
    ));
    let other = Facts {
        email: Some(Code::Number(1)),
        ..facts()
    };
    assert_ne!(
        set_hash(&[&invoice_send(&facts()).expect("well formed")]),
        set_hash(&[&invoice_send(&other).expect("well formed")])
    );
}
