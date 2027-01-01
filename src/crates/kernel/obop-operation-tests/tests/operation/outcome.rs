use obop_operation::{Answer, Declaration, Failure, Operation, Outcome, Proof, Reason};

use crate::support::{declaration, operation};

fn status(operation: &Operation, status: u16, body: &str) -> Outcome {
    operation.classify(Answer::Status {
        status,
        body: body.as_bytes(),
    })
}

#[test]
fn only_a_failure_before_sending_releases() {
    let operation = operation();
    let mut released = Vec::new();
    for failure in Failure::ALL {
        match operation.classify(Answer::Failed(failure)) {
            Outcome::Released(Reason::Failed(f)) => released.push(f.as_str()),
            Outcome::Unknown(Reason::Failed(f)) => assert_eq!(f, failure),
            other => panic!("{failure:?} gave {other:?}"),
        }
    }
    assert_eq!(
        released,
        [
            "held_back",
            "bad_url",
            "host_not_allowed",
            "blocked_address",
            "unresolved",
            "request_too_large",
        ]
    );
}

#[test]
fn of_all_statuses_only_401_and_403_release() {
    let operation = operation();
    for code in 100..600_u16 {
        let outcome = status(&operation, code, "");
        match code {
            401 | 403 => assert_eq!(outcome, Outcome::Released(Reason::Status(code))),
            200..=299 => {
                assert_eq!(outcome, Outcome::Unknown(Reason::NoProof { status: code }));
            }
            _ => assert_eq!(outcome, Outcome::Unknown(Reason::Status(code))),
        }
    }
}

#[test]
fn an_id_is_proof_bare_or_in_its_field_and_nothing_else_is() {
    let operation = operation();
    for body in ["4711", r#"{"Id":4711}"#, r#"{"Id":4711,"Name":"x"}"#] {
        assert_eq!(
            status(&operation, 200, body),
            Outcome::Accepted { id: Some(4711) },
            "{body}"
        );
    }
    for body in [
        "",
        "0",
        "-1",
        "47.11",
        "\"4711\"",
        "true",
        "null",
        "[4711]",
        "{}",
        r#"{"id":4711}"#,
        r#"{"Id":"4711"}"#,
        r#"{"Id":0}"#,
        r#"{"Data":{"Id":4711}}"#,
        "<html>ok</html>",
    ] {
        assert_eq!(
            status(&operation, 200, body),
            Outcome::Unknown(Reason::NoProof { status: 200 }),
            "{body}"
        );
    }
}

#[test]
fn where_the_status_is_the_proof_any_success_is_accepted() {
    let operation = Operation::declare(Declaration {
        proof: Proof::Status,
        ..declaration()
    })
    .expect("well formed");
    assert_eq!(status(&operation, 204, ""), Outcome::Accepted { id: None });
    assert_eq!(
        status(&operation, 500, ""),
        Outcome::Unknown(Reason::Status(500))
    );
}

#[test]
fn an_operation_may_release_more_only_where_it_says_so() {
    let operation = Operation::declare(Declaration {
        also_released: vec![422],
        ..declaration()
    })
    .expect("well formed");
    assert_eq!(
        status(&operation, 422, ""),
        Outcome::Released(Reason::Status(422))
    );
    assert_eq!(
        status(&operation, 400, ""),
        Outcome::Unknown(Reason::Status(400))
    );
}
