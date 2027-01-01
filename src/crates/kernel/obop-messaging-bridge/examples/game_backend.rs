//! No-network fixture by default. A real trusted game service persists the event and signs it in
//! its own durable outbox. Never put signing secrets in a game client or private chat in telemetry.
use obop_messaging_bridge::{
    Provider,
    service_event::{Audience, Origin, PublicSource, counter, stage},
    standard,
};
fn main() {
    let channel = PublicSource {
        destination: Provider::Discord,
        origin: Origin::Game,
        scope: "demo.game",
        channel: "synthetic-obop-channel",
        approved_public_mirror: true,
    };
    // In production `audience` comes from authoritative backend rules, not a client-supplied flag.
    let public = stage(
        &channel,
        Audience::Public,
        "event-42",
        "Pilot",
        "Synthetic public event",
    )
    .expect("authorized public event");
    let private = stage(
        &channel,
        Audience::Clan,
        "event-43",
        "Pilot",
        "Never leave the game",
    );
    assert!(private.is_none());
    let raw = serde_json::to_vec(&public).unwrap();
    let key = public["event_key"].as_str().unwrap();
    // Local synthetic HMAC fixture only. In production use the dedicated native webhook signing key.
    assert!(standard("synthetic-test-signing-secret", key, 1000, &raw).is_some());
    let aggregate = counter(Origin::Game, false);
    assert!(!aggregate.to_string().contains("Never leave the game"));
    println!("Public stage payload: {}", public);
    println!("Separate observation payload: {}", aggregate);
    // The native publisher webhook is /hooks/in/{connection}. Send its exact body with
    // webhook-id, webhook-timestamp and webhook-signature; 202 confirms acceptance, 401 after an
    // ambiguous retry requires review. Never send the event to a provider directly from a client.
    // Observability: POST the independent aggregate counter to /hooks/observe/{source} with that
    // source's dedicated bearer write key. 204 means accepted; don't replay an ambiguous counter.
}
