//! The assistant's calls to its model service as a data flow (D54, D117).

use obop_assistant_flow::{PROVIDER, Refusal, Sent, Service, authorise, leaves, refused};
use obop_assistant_flow::{agreement_recorded, register_row};
use obop_connector_core::model::{EGRESS_POLICY, FLOW_LOG, INSTANCE, PROVIDER_POLICY};
use obop_storage::{Backend, Fields};
use serde_json::{Value as J, json};

fn store() -> std::sync::Arc<dyn Backend> {
    obop_storage::open("memory:").unwrap()
}

fn fields(v: J) -> Fields {
    v.as_object().unwrap().clone()
}

/// Save (or change) the instance's policy.
fn instance(b: &dyn Backend, v: J) {
    if b.get(EGRESS_POLICY, INSTANCE).unwrap().is_some() {
        b.update(EGRESS_POLICY, INSTANCE, &fields(v)).unwrap();
    } else {
        b.insert(EGRESS_POLICY, INSTANCE, &fields(v)).unwrap();
    }
}

/// Save (or change) the administrator's policy for the model service.
fn own(b: &dyn Backend, v: J) {
    if b.get(PROVIDER_POLICY, "p").unwrap().is_some() {
        b.update(PROVIDER_POLICY, "p", &fields(v)).unwrap();
    } else {
        let mut f = fields(v);
        f.insert("provider".into(), J::from(PROVIDER));
        b.insert(PROVIDER_POLICY, "p", &f).unwrap();
    }
}

fn service() -> Service {
    Service {
        host: Some("models.example.test".into()),
        in_eu: false,
        on: true,
    }
}

/// The set-ups of today keep working: nothing saved, and an instance whose administrator only ever
/// saved the instance's own policy (which stores `require_dpa`).
#[test]
fn with_no_policy_for_the_service_a_call_may_leave() {
    let b = store();
    assert_eq!(authorise(&*b, &service()), Ok(()));
    instance(
        &*b,
        json!({"flows_enabled": true, "eu_only": false, "require_dpa": true, "host_allowlist": ""}),
    );
    assert_eq!(authorise(&*b, &service()), Ok(()));
    assert!(!agreement_recorded(&*b), "and nobody claims an agreement");
}

#[test]
fn the_master_switch_and_the_list_of_hosts_hold() {
    let b = store();
    instance(&*b, json!({"flows_enabled": false}));
    assert_eq!(authorise(&*b, &service()), Err(Refusal::FlowsOff));
    instance(
        &*b,
        json!({"flows_enabled": true, "host_allowlist": "hooks.example.org, *.example.test"}),
    );
    assert_eq!(authorise(&*b, &service()), Ok(()));
    instance(&*b, json!({"host_allowlist": "hooks.example.org"}));
    assert_eq!(authorise(&*b, &service()), Err(Refusal::HostNotAllowed));
    // A client that names no host is not on a list either.
    instance(&*b, json!({"host_allowlist": "*.example.test"}));
    let nameless = Service {
        host: None,
        ..service()
    };
    assert_eq!(authorise(&*b, &nameless), Err(Refusal::HostNotAllowed));
}

#[test]
fn a_saved_policy_holds_in_full() {
    let b = store();
    own(&*b, json!({"enabled": false, "dpa_recorded": true}));
    assert_eq!(authorise(&*b, &service()), Err(Refusal::SwitchedOff));
    // Switched on without an agreement: refused while the instance requires one, which it does
    // until somebody says otherwise.
    own(&*b, json!({"enabled": true, "dpa_recorded": false}));
    assert_eq!(authorise(&*b, &service()), Err(Refusal::NoAgreement));
    own(&*b, json!({"dpa_recorded": true}));
    assert_eq!(authorise(&*b, &service()), Ok(()));
    assert!(agreement_recorded(&*b));
    own(&*b, json!({"dpa_recorded": false}));
    instance(&*b, json!({"require_dpa": false}));
    assert_eq!(authorise(&*b, &service()), Ok(()));
}

#[test]
fn an_instance_that_is_eu_only_asks_a_service_that_is_said_to_be_in_the_eu() {
    let b = store();
    instance(&*b, json!({"eu_only": true}));
    assert_eq!(authorise(&*b, &service()), Err(Refusal::NotInEu));
    let in_eu = Service {
        in_eu: true,
        ..service()
    };
    assert_eq!(authorise(&*b, &in_eu), Ok(()));
}

/// D74: a store that cannot be read is not "nothing set", neither for the instance's policy nor for
/// the administrator's word about the service.
#[test]
fn a_policy_that_cannot_be_read_is_never_a_yes() {
    use obop_storage::testing::{Flaky, Mode};
    let (flaky, b) = Flaky::memory();
    assert_eq!(authorise(&*b, &service()), Ok(()));
    for model in [EGRESS_POLICY, PROVIDER_POLICY] {
        flaky.refuse_model(model, Mode::Reads);
        assert!(
            matches!(authorise(&*b, &service()), Err(Refusal::StoreBusy(_))),
            "{model}"
        );
        flaky.allow_models();
    }
}

#[test]
fn a_turn_is_one_row_that_is_brought_up_to_date_before_each_call() {
    let b = store();
    let first = Sent {
        what: vec!["message".into()],
        results: 0,
        hash: "aa".into(),
    };
    let id = leaves(&*b, "ada", None, &first).unwrap();
    let f = b.get(FLOW_LOG, &id).unwrap().unwrap();
    assert_eq!(f["owner_user"], "ada");
    assert_eq!(f["direction"], "outbound");
    assert_eq!(f["model"], "ai_message");
    assert_eq!(f["outcome"], "released");
    assert_eq!(f["record_count"], 1);
    assert_eq!(f["fields_sent"], "message");
    assert_eq!(f["masking_mode"], "allow=1");
    assert_eq!(f["payload_hash"], "aa");
    let second = Sent {
        what: vec!["message".into(), "lead.list".into()],
        results: 2,
        hash: "bb".into(),
    };
    assert_eq!(leaves(&*b, "ada", Some(&id), &second).unwrap(), id);
    let rows = b.list(FLOW_LOG).unwrap();
    assert_eq!(rows.len(), 1);
    let f = &rows[0].1;
    assert_eq!(f["fields_sent"], "message,lead.list");
    assert_eq!(f["masking_mode"], "allow=1;mask=2");
    assert_eq!(f["record_count"], 3);
    assert_eq!(f["payload_hash"], "bb");
    assert_eq!(f["owner_user"], "ada", "the rest of the row stays");
}

#[test]
fn a_call_that_did_not_go_is_a_row_with_its_reason() {
    let b = store();
    refused(&*b, "ada", &Refusal::NoAgreement).unwrap();
    let rows = b.list(FLOW_LOG).unwrap();
    assert_eq!(rows.len(), 1);
    let f = &rows[0].1;
    assert_eq!(
        (&f["outcome"], &f["record_count"]),
        (&json!("refused"), &json!(0))
    );
    assert!(
        f["reason"].as_str().unwrap().contains("no agreement"),
        "{f:?}"
    );
}

#[test]
fn the_records_of_processing_say_where_the_assistant_sends_and_what_is_recorded() {
    let b = store();
    let row = |s: &Service| register_row(&*b, s, "The company", "Not verified", "Answer people");
    let r = row(&service());
    assert_eq!(r["recipient"], "The company (models.example.test)");
    assert_eq!(r["agreement_recorded"], "no");
    assert_eq!(r["legal_basis"], "not recorded");
    assert_eq!(r["state"], "connected");
    assert!(
        r["transfer_basis"]
            .as_str()
            .unwrap()
            .starts_with("not established")
    );
    own(
        &*b,
        json!({"enabled": true, "dpa_recorded": true, "legal_basis": "contract"}),
    );
    let r = row(&Service {
        in_eu: true,
        ..service()
    });
    assert_eq!(r["agreement_recorded"], "yes");
    assert_eq!(r["legal_basis"], "contract");
    assert!(r["transfer_basis"].as_str().unwrap().starts_with("EU"));
    // Stopped by a policy, or switched off in the instance: the row stays and says so.
    let off = Service {
        on: false,
        ..service()
    };
    assert_eq!(row(&off)["state"], "paused");
    own(&*b, json!({"enabled": false}));
    assert_eq!(row(&service())["state"], "paused");
}
