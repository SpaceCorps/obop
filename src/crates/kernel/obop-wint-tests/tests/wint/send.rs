use obop_wint::{
    Code, Expected, Facts, Found, MailOptions, SendRequest, Stop, invoice_send, mail_options,
    reconcile_send, send,
};
use serde_json::{Value, json};

use crate::support::{bytes, facts, invoice_json, mail_json, read_invoice, value};

fn expected() -> Expected {
    Expected {
        invoice_id: 500,
        customer_id: 77,
        total: 24_875,
        currency: Code::Word("SEK".into()),
        reference: "inv-0001".into(),
        recipient: None,
    }
}

fn mail(json: &Value) -> MailOptions {
    mail_options(&bytes(json)).expect("readable")
}

fn sent(expected: &Expected, invoice: &Value, options: &Value) -> Result<SendRequest, Stop> {
    send(expected, &read_invoice(invoice), &mail(options), &facts())
}

#[test]
fn the_golden_body_passes_its_declaration_and_repeats_wints_mail_options() {
    let request = sent(&expected(), &invoice_json(), &mail_json()).expect("sends");
    assert_eq!(request.target, "/api/Invoice/Send/500");
    assert_eq!(
        value(&request.body),
        json!({"InvoiceSendMethod": "Email", "MailOptions": mail_json()})
    );
    invoice_send(&facts())
        .expect("well formed")
        .check_body(&request.body)
        .expect("declared");
}

#[test]
fn nothing_is_sent_while_wints_values_are_unconfirmed() {
    let invoice = read_invoice(&invoice_json());
    let options = mail(&mail_json());
    for facts in [
        Facts::assumed(),
        Facts {
            email: None,
            ..facts()
        },
        Facts {
            not_sent: None,
            ..facts()
        },
        Facts {
            sent: None,
            ..facts()
        },
    ] {
        assert!(matches!(
            send(&expected(), &invoice, &options, &facts),
            Err(Stop::Unconfirmed(_))
        ));
    }
    // The status of a cancelled invoice is not waited for.
    let cancelled_unknown = Facts {
        cancelled: None,
        ..facts()
    };
    assert!(send(&expected(), &invoice, &options, &cancelled_unknown).is_ok());
}

#[test]
fn an_invoice_that_is_not_the_one_agreed_is_not_sent() {
    for (field, changed, why) in [
        ("CustomerId", json!(78), "customer"),
        ("Status", json!(2), "status"),
        ("Status", json!(5), "status"),
        ("Status", json!("1"), "status"),
        ("TotalAmount", json!(248.76), "total"),
        (
            "ExternalInvoiceReferences",
            json!(["inv-0002"]),
            "reference",
        ),
        ("ExternalInvoiceReferences", json!(null), "reference"),
    ] {
        let mut invoice = invoice_json();
        invoice[field] = changed;
        assert_eq!(
            sent(&expected(), &invoice, &mail_json()),
            Err(Stop::Differs(why)),
            "{field}"
        );
    }
    let bound_elsewhere = Expected {
        invoice_id: 501,
        ..expected()
    };
    assert_eq!(
        sent(&bound_elsewhere, &invoice_json(), &mail_json()),
        Err(Stop::Differs("invoice"))
    );
}

#[test]
fn an_expected_recipient_only_ever_stops_a_send() {
    let same = Expected {
        recipient: Some("Billing@Example.test".into()),
        ..expected()
    };
    let request = sent(&same, &invoice_json(), &mail_json()).expect("sends");
    assert_eq!(
        value(&request.body)["MailOptions"]["To"]["Address"],
        "billing@example.test"
    );
    let other = Expected {
        recipient: Some("someone@example.test".into()),
        ..expected()
    };
    assert_eq!(
        sent(&other, &invoice_json(), &mail_json()),
        Err(Stop::Differs("recipient"))
    );
}

#[test]
fn only_one_plain_address_is_sent_to() {
    for address in [
        "",
        "billing",
        "@example.test",
        "a@b@example.test",
        "a@example.test,b@example.test",
        "a@example.test; b@example.test",
        "A <a@example.test>",
        "a@example.test\r\nBcc: b@example.test",
    ] {
        let mut options = mail_json();
        options["To"]["Address"] = json!(address);
        assert!(
            matches!(
                sent(&expected(), &invoice_json(), &options),
                Err(Stop::Unmapped(_))
            ),
            "{address:?}"
        );
    }
}

#[test]
fn an_unknown_send_is_judged_by_the_status() {
    let with = |status: u64| {
        let mut invoice = invoice_json();
        invoice["Status"] = json!(status);
        read_invoice(&invoice)
    };
    assert_eq!(reconcile_send(&with(2), &facts()), Found::Invoice(500));
    assert_eq!(reconcile_send(&with(1), &facts()), Found::Nothing);
    assert_eq!(
        reconcile_send(&with(3), &facts()),
        Found::Unclear(vec![500])
    );
    assert_eq!(
        reconcile_send(&with(1), &Facts::assumed()),
        Found::Unclear(vec![500])
    );
}

#[test]
fn an_invoice_in_another_currency_or_in_none_that_is_stated_is_not_sent() {
    for currency in [json!("EUR"), json!(null)] {
        let mut invoice = invoice_json();
        invoice["Currency"] = currency.clone();
        assert_eq!(
            sent(&expected(), &invoice, &mail_json()),
            Err(Stop::Differs("currency")),
            "{currency}"
        );
    }
}

#[test]
fn what_a_person_cannot_read_as_it_is_sent_stops_the_send() {
    for (pointer, text) in [
        ("/To/Address", "billing@\u{202e}tset.elpmaxe"),
        ("/From/Name", "Example\u{200b} Books"),
        ("/From/Address", "books@exa\u{ad}mple.test"),
        ("/Subject", "Invoice \u{2066}21\u{2069}"),
        ("/Message", "Hello\u{2028}there"),
        ("/Subject", ""),
        ("/Subject", "   "),
        ("/Message", "\n\n"),
    ] {
        let mut options = mail_json();
        *options.pointer_mut(pointer).expect("the place") = json!(text);
        assert!(
            sent(&expected(), &invoice_json(), &options).is_err(),
            "{pointer} {text:?}"
        );
    }
}

#[test]
fn a_send_body_with_another_method_is_refused() {
    let request = sent(&expected(), &invoice_json(), &mail_json()).expect("sends");
    let mut body = value(&request.body);
    body["InvoiceSendMethod"] = json!(999);
    assert!(
        invoice_send(&facts())
            .expect("well formed")
            .check_body(&bytes(&body))
            .is_err()
    );
}
