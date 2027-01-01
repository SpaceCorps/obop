use obop_messaging_bridge::{
    Provider,
    service_event::{Audience, Origin, PublicSource, counter, stage},
};
#[test]
fn only_explicit_public_and_no_private_payload() {
    let mut s = PublicSource {
        destination: Provider::Discord,
        origin: Origin::Game,
        scope: "scope",
        channel: "source",
        approved_public_mirror: true,
    };
    let event = stage(&s, Audience::Public, "id", "A", "hello").unwrap();
    assert_eq!(event.as_object().unwrap().len(), 5);
    assert!(event.get("sender_id").is_none());
    for audience in [
        Audience::Private,
        Audience::Direct,
        Audience::Clan,
        Audience::Party,
        Audience::Support,
        Audience::Staff,
    ] {
        assert!(stage(&s, audience, "id", "A", "private secret").is_none())
    }
    let metric = counter(Origin::Game, false);
    assert_eq!(metric["tags"]["outcome"], "withheld");
    assert!(!metric.to_string().contains("private secret"));
    assert!(metric.get("content").is_none());
    s.destination = Provider::Instagram;
    assert!(stage(&s, Audience::Public, "id", "A", "hello").is_none());
    s.destination = Provider::Telegram;
    s.approved_public_mirror = false;
    assert!(stage(&s, Audience::Public, "id", "A", "hello").is_none());
}
#[test]
fn stable_retry_and_scope_namespaces() {
    let mut s = PublicSource {
        destination: Provider::Telegram,
        origin: Origin::Service,
        scope: "s1",
        channel: "source",
        approved_public_mirror: true,
    };
    let a = stage(&s, Audience::Public, "id", "A", "hello").unwrap();
    assert_eq!(a, stage(&s, Audience::Public, "id", "A", "hello").unwrap());
    s.scope = "s2";
    let b = stage(&s, Audience::Public, "id", "A", "hello").unwrap();
    assert_ne!(a["event_key"], b["event_key"]);
    assert_eq!(b["origin"], "other");
}
