use obop_operation::{Answer, Outcome, Reason};
use obop_wint::{Found, Source, Stop, draft, draft_create, reconcile_draft, verify_created};
use serde_json::json;

use crate::support::{customer, facts, invoice_json, read_invoice, settings, source, value};

fn made(source: &Source) -> Result<obop_wint::DraftRequest, Stop> {
    draft(source, &settings(), &customer(), &[], &facts())
}

#[test]
fn the_golden_body_passes_its_declaration() {
    let request = made(&source()).expect("maps");
    assert_eq!(request.target, "/api/Invoice");
    assert_eq!(
        value(&request.body),
        json!({
            "CustomerId": 77,
            "Currency": "SEK",
            "Language": "sv",
            "PostingDate": "2027-01-05",
            "DeliveryDate": "2027-01-05",
            "DueDate": "2027-02-04",
            "Notes": "Thank you",
            "ExternalInvoiceReferences": ["inv-0001"],
            "UseStrictValidation": true,
            "Rows": [{
                "ArticleId": 3,
                "Unit": {"Id": 4, "Name": "h"},
                "Quantity": 2,
                "Description": "Work",
                "UnitPrice": 99.5,
                "Vat": 25,
            }],
        })
    );
    let operation = draft_create().expect("well formed");
    let body = operation.check_body(&request.body).expect("declared");
    assert_eq!(operation.amount_bound(&body), Some(24_875));
}

#[test]
fn what_cannot_be_mapped_is_refused() {
    type Change = fn(&mut Source);
    let cases: [(Change, &str); 7] = [
        (|s| s.credit_note = true, "a credit note"),
        (|s| s.total = -1, "a total that is not above zero"),
        (|s| s.net = 0, "a total that is not above zero"),
        (|s| s.reference.clear(), "no reference"),
        (|s| s.due_date = "2027-02-30".into(), "a date"),
        (|s| s.currency = "EUR".into(), "the currency"),
        (|s| s.rows[0].quantity = i64::MAX, "a number out of range"),
    ];
    for (change, why) in cases {
        let mut source = source();
        change(&mut source);
        assert_eq!(made(&source), Err(Stop::Unmapped(why)));
    }
}

#[test]
fn a_body_over_the_declaration_never_leaves_the_builder() {
    for change in [
        (|s: &mut Source| s.rows.clear()) as fn(&mut Source),
        |s| s.rows[0].description = "x".repeat(501),
        |s| s.vat_percent = 10_001,
        |s| s.reference = "x".repeat(65),
    ] {
        let mut source = source();
        change(&mut source);
        assert!(matches!(made(&source), Err(Stop::Refused(_))));
    }
}

#[test]
fn an_invoice_that_may_be_there_already_stops_the_create() {
    let stopped = |change: fn(&mut serde_json::Value)| {
        let mut listed = invoice_json();
        change(&mut listed);
        draft(
            &source(),
            &settings(),
            &customer(),
            &[read_invoice(&listed)],
            &facts(),
        )
    };
    let duplicate = Err(Stop::Duplicate(500));
    // The same reference, whatever else differs and even when cancelled.
    assert_eq!(
        stopped(|i| {
            i["CustomerId"] = json!(1);
            i["Status"] = json!(5);
        }),
        duplicate
    );
    // The same customer, date and net, with no reference: none listed, or none returned.
    for change in [
        (|i: &mut serde_json::Value| i["ExternalInvoiceReferences"] = json!([]))
            as fn(&mut serde_json::Value),
        |i| i["ExternalInvoiceReferences"] = json!(null),
    ] {
        assert_eq!(stopped(change), duplicate);
    }
    // Cancelled, or another customer, date or net, with no reference.
    for change in [
        (|i: &mut serde_json::Value| i["Status"] = json!(5)) as fn(&mut serde_json::Value),
        |i| i["CustomerId"] = json!(1),
        |i| i["PostingDate"] = json!("2027-01-06"),
        |i| i["NetAmount"] = json!(199.01),
    ] {
        let mut listed = invoice_json();
        listed["ExternalInvoiceReferences"] = json!(["other"]);
        change(&mut listed);
        let made = draft(
            &source(),
            &settings(),
            &customer(),
            &[read_invoice(&listed)],
            &facts(),
        );
        assert!(made.is_ok(), "{listed}");
    }
}

#[test]
fn both_forms_of_the_create_answer_name_the_invoice_and_nothing_else_does() {
    let operation = draft_create().expect("well formed");
    let answer = |body: &str| {
        operation.classify(Answer::Status {
            status: 200,
            body: body.as_bytes(),
        })
    };
    for body in ["500", r#"{"Id":500}"#] {
        assert_eq!(answer(body), Outcome::Accepted { id: Some(500) }, "{body}");
    }
    for body in ["", "\"500\"", r#"{"InvoiceId":500}"#, "[500]", "OK"] {
        assert_eq!(
            answer(body),
            Outcome::Unknown(Reason::NoProof { status: 200 }),
            "{body}"
        );
    }
}

#[test]
fn an_unknown_create_is_looked_up_and_only_a_clear_match_is_taken() {
    let listed = |references: serde_json::Value, id: u64| {
        let mut invoice = invoice_json();
        invoice["ExternalInvoiceReferences"] = references;
        invoice["Id"] = json!(id);
        obop_wint::invoice(&crate::support::bytes(&invoice), id).expect("readable")
    };
    let look = |list: &[obop_wint::Invoice]| {
        reconcile_draft(list, "inv-0001", 77, "2027-01-05", 19_900, &facts())
    };
    assert_eq!(look(&[]), Found::Nothing);
    assert_eq!(
        look(&[listed(json!(["inv-0001"]), 500)]),
        Found::Invoice(500)
    );
    assert_eq!(look(&[listed(json!(null), 500)]), Found::Unclear(vec![500]));
    assert_eq!(
        look(&[listed(json!(["inv-0001"]), 500), listed(json!(null), 501)]),
        Found::Unclear(vec![500, 501])
    );
}

#[test]
fn a_draft_read_back_with_another_total_is_reported() {
    let source = source();
    assert_eq!(
        verify_created(&read_invoice(&invoice_json()), &source, 77),
        Ok(())
    );
    for (field, value, why) in [
        ("TotalAmount", json!(249.0), "total"),
        ("NetAmount", json!(199.5), "total"),
        ("CustomerId", json!(78), "customer"),
        ("ExternalInvoiceReferences", json!(["other"]), "reference"),
    ] {
        let mut invoice = invoice_json();
        invoice[field] = value;
        assert_eq!(
            verify_created(&read_invoice(&invoice), &source, 77),
            Err(Stop::Differs(why))
        );
    }
}

#[test]
fn a_missing_reference_rules_no_invoice_of_the_customer_out_of_an_unknown_create() {
    let listed = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut invoice = invoice_json();
        change(&mut invoice);
        read_invoice(&invoice)
    };
    let look = |list: &[obop_wint::Invoice]| {
        reconcile_draft(list, "inv-0001", 77, "2027-01-05", 19_900, &facts())
    };
    // None, an empty one or blank ones, which may be what a list says that does not fill the
    // field.
    for references in [
        json!(null),
        json!([]),
        json!([""]),
        json!([" "]),
        json!(["", " \t\n"]),
    ] {
        // The amount or the day is not written as it is here.
        for (field, written) in [
            ("NetAmount", json!(199.01)),
            ("PostingDate", json!("2027-01-04T23:00:00Z")),
        ] {
            let there = listed(&|i| {
                i["ExternalInvoiceReferences"] = references.clone();
                i[field] = written.clone();
            });
            assert_eq!(
                look(&[there]),
                Found::Unclear(vec![500]),
                "{field} {references}"
            );
        }
    }
    // What does rule an invoice out: a reference of its own, another customer, cancelled.
    for (field, value) in [
        ("ExternalInvoiceReferences", json!(["other"])),
        ("ExternalInvoiceReferences", json!(["", "other"])),
        ("CustomerId", json!(78)),
        ("Status", json!(5)),
    ] {
        let there = listed(&|i| {
            i["ExternalInvoiceReferences"] = json!(null);
            i["NetAmount"] = json!(199.01);
            i[field] = value.clone();
        });
        assert_eq!(look(&[there]), Found::Nothing, "{field}");
    }
    // An invoice that carries the reference is taken however many others carry none.
    let ours = listed(&|_| {});
    let mut other = ours.clone();
    other.id = 501;
    other.net = 1;
    other.references = None;
    assert_eq!(look(&[ours, other]), Found::Invoice(500));
}

#[test]
fn until_the_status_of_a_cancelled_invoice_is_known_every_status_counts() {
    let mut listed = invoice_json();
    listed["ExternalInvoiceReferences"] = json!([]);
    listed["Status"] = json!(5);
    let listed = [read_invoice(&listed)];
    assert_eq!(
        draft(
            &source(),
            &settings(),
            &customer(),
            &listed,
            &obop_wint::Facts::assumed()
        ),
        Err(Stop::Duplicate(500))
    );
    assert_eq!(
        reconcile_draft(
            &listed,
            "inv-0001",
            77,
            "2027-01-05",
            19_900,
            &obop_wint::Facts::assumed()
        ),
        Found::Unclear(vec![500])
    );
}

#[test]
fn a_draft_body_that_does_not_ask_for_strict_validation_is_refused() {
    let operation = draft_create().expect("well formed");
    let mut body = value(&made(&source()).expect("maps").body);
    body["UseStrictValidation"] = json!(false);
    assert!(operation.check_body(&crate::support::bytes(&body)).is_err());
}
