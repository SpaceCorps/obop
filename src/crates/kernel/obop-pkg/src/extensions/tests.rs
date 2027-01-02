use super::*;
use crate::{Bundled, Installer, admin_module, register_admin};
use obop_commands::{CallError, Principal};
use obop_outbound::net::testserver;

const PACK: &str = include_str!("../../../../../examples/extensions/parcel.toml");

fn setup() -> (Arc<Dispatcher>, Store, Arc<Installer>) {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    let inst = Installer::new(store.clone(), &d, vec![admin_module()], Arc::new(Bundled));
    register_admin(&d, &inst);
    let (review, allowed) = inst
        .plan_text(crate::installer::Request::Manifest(PACK))
        .unwrap();
    assert!(allowed, "{review}");
    assert!(
        review.contains("parcel.send_weight") && review.contains("https://app.example.org/parcel")
    );
    assert!(review.contains(&sha256_hex(PACK.as_bytes())));
    inst.install(PACK, "upload", "alex").unwrap();
    (d, store, inst)
}

#[test]
fn the_manifest_is_a_bounded_capability_request() {
    let package = Manifest::parse(PACK).unwrap();
    assert!(package.groups().iter().any(|g| g == "parcel.dispatch"));
    let module = package.to_module().unwrap();
    assert_eq!(module.network_destinations, ["app.example.org"]);
    assert_eq!(module.models[0].commands.len(), 2);
    assert!(module.models[0].commands.iter().all(|c| c.needs_approval));
    for (from, to) in [
        ("send_weight", "weigh"),
        ("weigh\"", "update\""),
        ("AGFzbQ0A", "AGFzbQEA"),
        ("AGFzbQ0A", "bad"),
        ("[\"weight\"]", "[\"owner\"]"),
        ("[\"weight\"]", "[\"unknown\"]"),
        ("class = \"none\"", "class = \"secret\""),
        ("class = \"none\"", "class = \"financial\""),
        ("[\"app.example.org\"]", "[\"*\"]"),
        ("app.example.org", "*.example.org"),
        ("https://", "http://"),
        ("https://", "https://person@"),
        (".org/parcel", ".org/parcel?key=secret"),
        ("endpoint =", "component = \"AGFzbQ0AAQA=\"\nendpoint ="),
    ] {
        assert!(
            Manifest::parse(&PACK.replace(from, to)).is_err(),
            "{from} -> {to}"
        );
    }
}

#[test]
fn dispatcher_authorizes_the_record_field_command_and_agent_before_a_call() {
    let (d, store, inst) = setup();
    let id = store
        .insert(
            "parcel",
            [
                ("owner".into(), Value::text("alex")),
                ("weight".into(), Value::Int(17)),
            ]
            .into(),
        )
        .unwrap();
    let input = Value::map([("id", Value::text(&id)), ("weight", Value::Int(300))]);
    let groups = ["parcel.user", "parcel.scale", "parcel.dispatch"];
    for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
        let run = |who: &Principal, cmd: &str| d.call(surface, who, &mut Vault::new(), cmd, &input);
        for cmd in ["parcel.weigh", "parcel.send_weight"] {
            let err = |who: &Principal| format!("{:?}", run(who, cmd).unwrap_err());
            assert!(err(&Principal::user("alex", &groups[..2])).contains("Forbidden"));
            assert!(err(&Principal::user("jo", &groups)).contains("record unavailable"));
            assert!(
                err(&Principal::user(
                    "alex",
                    &["parcel.user", "parcel.dispatch"]
                ))
                .contains("field unavailable")
            );
            assert!(err(&Principal::user("alex", &groups)).contains(NO_GRANT));
            assert!(matches!(
                run(&Principal::agent("alex/agent", &groups, &groups), cmd),
                Err(CallError::ApprovalRequired { .. })
            ));
        }
    }
    assert_eq!(store.count("parcel"), 1);
    inst.uninstall("parcel").unwrap();
    assert!(d.command_facts("parcel.weigh").is_none());
    assert!(d.command_facts("parcel.send_weight").is_none());
}

fn remote() -> Command {
    Command {
        module: "parcel".into(),
        id: "parcel.send_weight".into(),
        digest: sha256_hex(PACK.as_bytes()),
        extension: Manifest::parse(PACK).unwrap().model[0].extension[1].clone(),
        hosts: vec!["app.example.org".into()],
    }
}

fn grant() -> Grant {
    Grant {
        instance: "a".into(),
        manifest_sha256: sha256_hex(PACK.as_bytes()),
        command: "parcel.send_weight".into(),
        webhook_secret: Some("abcdefghijklmnopqrstuvwxyz012345".into()),
    }
}

#[test]
fn grants_are_bound_to_this_database_command_and_exact_installed_manifest() {
    let (_d, store, inst) = setup();
    let backend = store.backend();
    backend
        .insert(
            obop_migrate::META_MODEL,
            obop_migrate::INSTANCE_ID,
            &[("id".into(), Json::from("a"))].into_iter().collect(),
        )
        .unwrap();
    let c = remote();
    let granted = |g| c.grant(&*backend, Grants { allow: vec![g] }).is_ok();
    assert!(granted(grant()));
    let details = inst.module_row(&inst.list().into_iter().find(|p| p.id == "parcel").unwrap());
    assert!(
        details.to_json()["warnings"]
            .to_string()
            .contains(&c.digest)
    );
    assert!(!granted(Grant {
        instance: "b".into(),
        ..grant()
    }));
    assert!(!granted(Grant {
        command: "parcel.weigh".into(),
        ..grant()
    }));
    assert!(!granted(Grant {
        manifest_sha256: sha256_hex(b"another release"),
        ..grant()
    }));
    let upgrade = PACK
        .replace("1.0.0", "1.0.1")
        .replace("app.example.org", "other.example.org");
    let (review, allowed) = inst
        .plan_text(crate::installer::Request::Manifest(&upgrade))
        .unwrap();
    assert!(allowed && review.contains("other.example.org"));
    inst.install(&upgrade, "upload", "alex").unwrap();
    assert!(!granted(grant()));
    inst.uninstall("parcel").unwrap();
    assert!(!granted(grant()));
}

#[test]
fn signed_call_through_the_connector_client_obeys_instance_and_trial_switches() {
    let mut c = remote();
    let server = testserver::serve(|_| testserver::ok("response never shown"));
    // The test client alone can send to loopback. Package URLs require HTTPS.
    c.extension.endpoint = Some(format!("http://127.0.0.1:{}/parcel", server.port));
    c.hosts = vec!["127.0.0.1".into()];
    let fields = || {
        [("weight".to_string(), Json::from(17))]
            .into_iter()
            .collect()
    };
    let trial = Client::new(ClientConfig {
        outbound: Outbound::parse(Some("trial")),
        allow_loopback: true,
        ..ClientConfig::default()
    });
    let store = Store::new();
    store
        .backend()
        .insert(
            "egress_policy",
            "instance",
            &[("flows_enabled".into(), Json::Bool(false))]
                .into_iter()
                .collect(),
        )
        .unwrap();
    assert!(
        c.send(&*store.backend(), &grant(), "event", fields())
            .unwrap_err()
            .contains("switched off")
    );
    assert!(c.post(&trial, &grant(), "event", fields()).is_err());
    let local = Client::new(ClientConfig {
        allow_loopback: true,
        ..ClientConfig::default()
    });
    c.post(&local, &grant(), "event", fields()).unwrap();
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert!(
        request
            .to_ascii_lowercase()
            .contains("webhook-signature: v1,")
    );
    assert!(!request.contains(&grant().webhook_secret.unwrap()));
    let body = request.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        serde_json::from_str::<Json>(body).unwrap(),
        json!({"command": c.id, "fields": {"weight": 17}})
    );
}
