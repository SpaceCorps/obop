use obop_messaging_bridge::{
    Provider, challenge, envelope, hash,
    inbound::{self, Source},
    provider, provider_ok, standard, standard_ok,
    state::Ledger,
};
use serde_json::json;
use std::collections::BTreeMap;
const SECRET: &str = "test-signing-secret-not-a-real-token";
fn src() -> Source {
    Source {
        scope: "fixture".into(),
        channel: "channel-1".into(),
        chat_type: "supergroup".into(),
        public_mirror: true,
        after: "123".into(),
        guild_id: "12".into(),
    }
}
fn fixture(p: Provider, event: &str, r: serde_json::Value) -> Vec<u8> {
    let m = p.model(event.split('.').next().unwrap());
    let action = event.split('.').nth(1).unwrap();
    serde_json::to_vec(
        &json!({"id":"delivery-1","model":m,"type":format!("{m}.{action}"),"records":[r]}),
    )
    .unwrap()
}
#[test]
fn standard_exact_vector() {
    assert_eq!(
        standard(
            "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw",
            "msg_p5jXN8AQM9LWM0D4loKWxJek",
            1614265330,
            b"{\"test\": 2432232314}"
        )
        .unwrap(),
        "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
    );
}
#[test]
fn signed_stale_tamper() {
    let s = standard(SECRET, "event", 1000, b"body").unwrap();
    assert!(standard_ok(SECRET, "event", 1000, &s, b"body", 1000));
    assert!(!standard_ok(SECRET, "event", 1000, &s, b"changed", 1000));
    assert!(!standard_ok(SECRET, "event", 1000, &s, b"body", 1301));
}
#[test]
fn telegram_secret() {
    assert!(provider_ok(Provider::Telegram, SECRET, SECRET, b"data"));
    assert!(!provider_ok(Provider::Telegram, SECRET, "wrong", b"data"));
}
#[test]
fn meta_hmac() {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    let mut h = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    h.update(b"body");
    let sig = format!(
        "sha256={}",
        h.finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    assert!(provider_ok(Provider::WhatsApp, SECRET, &sig, b"body"));
    assert!(!provider_ok(Provider::Instagram, SECRET, &sig, b"changed"));
}
#[test]
fn meta_challenge() {
    assert!(challenge("subscribe", SECRET, SECRET, "12345"));
    assert!(!challenge("subscribe", "bad", SECRET, "12345"));
}
#[test]
fn outbound_discord_mentions() {
    let r = provider::request(
        Provider::Discord,
        "synthetic-token-not-used",
        "",
        "",
        "12345",
        "@everyone",
        "nonce",
    )
    .unwrap();
    assert_eq!(r.data["allowed_mentions"]["parse"], json!([]));
    assert_eq!(r.data["enforce_nonce"], true);
    assert_eq!(r.url, "https://discord.com/api/v10/channels/12345/messages");
}
#[test]
fn outbound_telegram() {
    let r = provider::request(
        Provider::Telegram,
        "12345:abcdefghijklmnopqrstuv",
        "",
        "",
        "-100123",
        "hello",
        "nonce",
    )
    .unwrap();
    assert_eq!(r.data["chat_id"], "-100123");
    assert!(
        provider::request(
            Provider::Telegram,
            "12345:abcdefghijklmnopqrstuv",
            "",
            "",
            "-100123",
            "@all",
            "nonce"
        )
        .is_none()
    );
}
#[test]
fn outbound_meta_shapes() {
    let w = provider::request(
        Provider::WhatsApp,
        "synthetic-token-not-used",
        "12345",
        "v27.0",
        "46701234567",
        "hello",
        "nonce",
    )
    .unwrap();
    assert_eq!(w.data["messaging_product"], "whatsapp");
    assert_eq!(w.data["text"]["body"], "hello");
    let i = provider::request(
        Provider::Instagram,
        "synthetic-token-not-used",
        "12345",
        "v27.0",
        "9876",
        "hello",
        "nonce",
    )
    .unwrap();
    assert_eq!(i.data["recipient"]["id"], "9876");
    assert_eq!(i.host, "graph.instagram.com");
}
#[test]
fn native_envelope_provider_isolation() {
    let rec = json!({"number":"COMM-1","route_key":"route-1","state":"approved","content":"hello"});
    let raw = fixture(Provider::Discord, "outbound.approve", rec);
    assert!(envelope(Provider::Discord, "delivery-1", &raw).is_some());
    assert!(envelope(Provider::Telegram, "delivery-1", &raw).is_none());
}
#[test]
fn public_only_and_no_meta_mirror() {
    let rec = json!({"event_key":"event-1","source_channel":"source-1","origin":"other","sender_name":"A","content":"hello"});
    assert!(
        envelope(
            Provider::Telegram,
            "delivery-1",
            &fixture(Provider::Telegram, "public_message.create", rec.clone())
        )
        .is_some()
    );
    assert!(
        envelope(
            Provider::WhatsApp,
            "delivery-1",
            &fixture(Provider::WhatsApp, "public_message.create", rec.clone())
        )
        .is_none()
    );
    assert!(
        envelope(
            Provider::Discord,
            "delivery-1",
            &fixture(Provider::Discord, "message.create", rec)
        )
        .is_none()
    );
}
#[test]
fn telegram_scoped_inbound() {
    let src = BTreeMap::from([("-100123".into(), src())]);
    let mut d = json!({"message":{"chat":{"id":-100123,"type":"supergroup"},"from":{"id":42,"is_bot":false,"first_name":"A"},"message_id":3,"date":1000,"text":"hello"}});
    assert_eq!(
        inbound::parse(Provider::Telegram, &d, "", &src, 1000).len(),
        1
    );
    d["message"]["from"]["is_bot"] = json!(true);
    assert!(inbound::parse(Provider::Telegram, &d, "", &src, 1000).is_empty());
}
#[test]
fn whatsapp_scope() {
    let src = BTreeMap::from([("46701234567".into(), src())]);
    let d = json!({"object":"whatsapp_business_account","entry":[{"changes":[{"field":"messages","value":{"metadata":{"phone_number_id":"12345"},"messages":[{"from":"46701234567","id":"wamid.a=","timestamp":"1000","type":"text","text":{"body":"hello"}}]}}]}]});
    assert_eq!(
        inbound::parse(Provider::WhatsApp, &d, "12345", &src, 1000).len(),
        1
    );
    assert!(inbound::parse(Provider::WhatsApp, &d, "other", &src, 1000).is_empty());
}
#[test]
fn instagram_echo() {
    let src = BTreeMap::from([("9876".into(), src())]);
    let mut d = json!({"object":"instagram","entry":[{"id":"12345","messaging":[{"sender":{"id":"9876"},"recipient":{"id":"12345"},"timestamp":1000000,"message":{"mid":"mid.a","text":"hello"}}]}]});
    assert_eq!(
        inbound::parse(Provider::Instagram, &d, "12345", &src, 1000).len(),
        1
    );
    d["entry"][0]["messaging"][0]["message"]["is_echo"] = json!(true);
    assert!(inbound::parse(Provider::Instagram, &d, "12345", &src, 1000).is_empty());
}
#[test]
fn durable_conflicts_and_windows() {
    let path = std::env::temp_dir().join(format!(
        "obop-messaging-fixture-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let l = Ledger::new(path.clone()).unwrap();
    l.bind("whatsapp", "account-a").unwrap();
    assert!(l.bind("whatsapp", "account-b").is_err());
    assert_eq!(l.claim("origin", &hash(&["body"]), 1000).unwrap(), "send");
    assert_eq!(l.claim("origin", &hash(&["body"]), 1000).unwrap(), "review");
    l.finish("origin", "sent", 0).unwrap();
    assert_eq!(l.claim("origin", &hash(&["body"]), 1000).unwrap(), "sent");
    assert_eq!(
        l.claim("origin", &hash(&["different"]), 1000).unwrap(),
        "conflict"
    );
    l.window("peer", 1000, 1000).unwrap();
    assert!(l.reply("peer", 1001).unwrap());
    assert!(!l.reply("peer", 87400).unwrap());
    assert!(!l.reply("other", 1001).unwrap());
    assert!(l.claim("overflow", "digest", u64::MAX).is_err());
    assert!(l.finish("origin", "retry", u64::MAX).is_err());
    assert!(l.window("peer", u64::MAX, u64::MAX).is_err());
    assert!(l.reply("peer", u64::MAX).is_err());
    assert!(
        l.insert("inbox", "digest", &json!({"content":"test"}))
            .unwrap()
    );
    assert!(
        !l.insert("inbox", "different", &json!({"content":"other"}))
            .unwrap()
    );
    l.inbox_finish("inbox", "accepted").unwrap();
    assert!(l.next().unwrap().is_none());
    drop(l);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn observability_metric_has_no_payload_or_identity() {
    let m = obop_messaging_bridge::metric(Provider::WhatsApp, "delivered").unwrap();
    assert_eq!(
        m,
        json!({"kind":"counter","name":"messaging.events","value":1,"tags":{"provider":"whatsapp","outcome":"delivered"}})
    );
    assert!(obop_messaging_bridge::metric(Provider::Discord, "private-user-id").is_none());
}

#[test]
fn ambiguous_json_rejected() {
    assert!(obop_messaging_bridge::strict_json(br#"{"x":1,"x":2}"#).is_none());
    assert!(obop_messaging_bridge::strict_json(br#"{"x":[{"a":1,"a":2}]}"#).is_none());
}

#[test]
fn native_masked_content_never_reaches_a_provider() {
    for value in ["psn_abc", "TKN_123", "[redacted]"] {
        let raw = fixture(
            Provider::Discord,
            "outbound.approve",
            json!({"number":"COMM-1","route_key":"route-1","state":"approved","content":value}),
        );
        assert!(envelope(Provider::Discord, "delivery-1", &raw).is_none());
        let raw = fixture(
            Provider::Discord,
            "public_message.create",
            json!({"event_key":"event-1","source_channel":"source-1","origin":"game","sender_name":value,"content":"hello"}),
        );
        assert!(envelope(Provider::Discord, "delivery-1", &raw).is_none());
    }
}
