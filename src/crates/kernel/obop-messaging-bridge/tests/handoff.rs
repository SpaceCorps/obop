use obop_messaging_bridge::{Provider, handoff, hash, state::Ledger};
use serde_json::json;
fn event(target: &str, record: &str, subject: &str, summary: &str, state: &str) -> Vec<u8> {
    let p = Provider::Discord;
    let m = p.model("handoff");
    serde_json::to_vec(&json!({"id":"delivery", "model":m,"type":format!("{m}.approve"),"records":[{"number":"HANDOFF-000001","source_message":"message-id","target_module":target,"target_record":record,"subject":subject,"summary":summary,"priority":"normal","state":state,"sender_name":"private-name","content":"private raw chat"}]})).unwrap()
}
#[test]
fn exact_approved_helpdesk_is_minimal() {
    let h = handoff::envelope(
        Provider::Discord,
        "delivery",
        &event(
            "helpdesk",
            "",
            "Reviewed subject",
            "Minimal support context",
            "approved",
        ),
    )
    .unwrap();
    let p = h.helpdesk_payload().unwrap();
    assert_eq!(
        p,
        json!({"subject":"Reviewed subject","category":"question","priority":"normal","description":"Minimal support context"})
    );
    assert!(!p.to_string().contains("private raw chat"));
    assert!(
        handoff::envelope(
            Provider::Discord,
            "delivery",
            &event(
                "helpdesk",
                "",
                "Reviewed subject",
                "Minimal support context",
                "draft"
            )
        )
        .is_none()
    );
    assert!(
        handoff::envelope(
            Provider::Telegram,
            "delivery",
            &event(
                "helpdesk",
                "",
                "Reviewed subject",
                "Minimal support context",
                "approved"
            )
        )
        .is_none()
    );
}
#[test]
fn crm_only_existing_lead_no_automatic_copy() {
    let h = handoff::envelope(
        Provider::Discord,
        "delivery",
        &event("crm", "lead-id", "", "", "approved"),
    )
    .unwrap();
    assert_eq!(h.crm_record(), Some("lead-id"));
    assert!(h.helpdesk_payload().is_none());
    assert!(
        handoff::envelope(
            Provider::Discord,
            "delivery",
            &event("crm", "lead-id", "Raw chat", "", "approved")
        )
        .is_none()
    );
    let r = h
        .receipt(Provider::Discord, "123", "lead-id", "lead-id")
        .unwrap();
    assert_eq!(r["target_module"], "crm");
    assert_eq!(r["source_message"], "message-id");
    assert!(r.get("content").is_none());
}
#[test]
fn optional_module_meta_requires_real_model_and_capability() {
    let d = json!({"modules":[{"models":[{"name":"helpdesk_ticket","can_create":false},{"name":"lead","can_create":false}]}]});
    assert!(!handoff::model_available(&d, "helpdesk_ticket", true));
    assert!(handoff::model_available(&d, "lead", false));
    assert!(!handoff::model_available(
        &json!({"name":"lead"}),
        "lead",
        false
    ));
    assert!(!handoff::model_available(&d, "absent", false));
}
#[test]
fn handoff_claim_precedes_write_and_replay_returns_link() {
    let path = std::env::temp_dir().join(format!(
        "obop-handoff-fixture-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let l = Ledger::new(path.clone()).unwrap();
    let id = hash(&["provider", "account", "message", "helpdesk"]);
    let digest = hash(&["approved"]);
    assert_eq!(l.claim_handoff(&id, &digest).unwrap().0, "create");
    assert_eq!(l.claim_handoff(&id, &digest).unwrap().0, "review");
    assert_eq!(l.claim_handoff(&id, "different").unwrap().0, "conflict");
    l.finish_handoff(&id, "linked", "ticket-id", "TCK-00001")
        .unwrap();
    assert_eq!(
        l.claim_handoff(&id, &digest).unwrap(),
        (
            "linked".to_string(),
            "ticket-id".to_string(),
            "TCK-00001".to_string()
        )
    );
    drop(l);
    std::fs::remove_file(path).unwrap();
}
