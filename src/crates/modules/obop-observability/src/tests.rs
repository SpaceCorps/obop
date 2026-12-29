use super::*;
use obop_commands::{Principal, Surface, Vault};

fn call(d: &Dispatcher, as_user: &Principal, s: Surface, cmd: &str, v: J) -> Result<J> {
    d.call(s, as_user, &mut Vault::new(), cmd, &Value::from_json(&v))
        .map(|r| r.value.to_json())
        .map_err(|e| format!("{e:?}"))
}

#[test]
fn shared_commands_permissions_and_credentials() {
    let d = Dispatcher::new();
    let store = Store::new();
    let db = store.backend();
    register(&d, &store);
    let admin = Principal::user("ana", &[READ, MANAGE]);
    let reader = Principal::user("bob", &[READ]);
    let cli = |cmd: &str, v: J| call(&d, &admin, Surface::Cli, cmd, v).unwrap();
    let catalogue = module();
    let commands = catalogue.models.iter().find(|m| m.name == OBS).unwrap();
    assert_eq!(commands.all_commands().len(), 5);
    assert!(!commands.is_generated_command("create"));
    for surface in [Surface::Cli, Surface::Mcp, Surface::Rest] {
        assert!(call(&d, &admin, surface, "observation.create", json!({})).is_err());
    }
    let id = cli(
        "observation_source.create",
        json!({"title":"shop","origin":"https://shop.test"}),
    )["id"]
        .clone();
    let source = id.as_str().unwrap();
    let input = json!({"source":id});
    assert!(
        call(
            &d,
            &reader,
            Surface::Mcp,
            "observation.rotate",
            input.clone()
        )
        .is_err()
    );
    let first = cli("observation.rotate", input.clone());
    let key = first["write_key"].as_str().unwrap();
    assert!(
        !cli("observation_source.list", json!({}))
            .to_string()
            .contains(key)
    );
    let event = json!({"name":"page_view","kind":"event"});
    let log = json!({"kind":"log","name":"orders","level":"error","message":"Card declined"});
    assert!(collect(&*db, source, Some("https://other.test"), None, &event).is_err());
    assert!(collect(&*db, source, Some("https://shop.test"), None, &log).is_err());
    collect(&*db, source, Some("https://shop.test"), None, &event).unwrap();
    collect(&*db, source, None, Some(key), &log).unwrap();
    let second = cli("observation.rotate", input.clone());
    assert!(collect(&*db, source, None, Some(key), &log).is_err());
    cli("observation.revoke", input);
    assert!(collect(&*db, source, None, second["write_key"].as_str(), &event).is_err());
    cli(
        "observation.ingest",
        json!({"source":id,"sample":{"kind":"counter","name":"orders","value":3}}),
    );
    for s in [Surface::Rest, Surface::Cli, Surface::Mcp] {
        let report = call(
            &d,
            &reader,
            s,
            "observation.query",
            json!({"request":{"queries":[{"name":"orders","kind":"counter","aggregate":"sum"}]}}),
        )
        .unwrap();
        assert_eq!(report["result"]["results"][0]["value"], 3.);
        assert_eq!(report["result"]["signals"].as_array().unwrap().len(), 3);
    }
    let logs = cli(
        "observation.logs",
        json!({"request":{"search":"declined","level":"error"}}),
    );
    assert_eq!(
        logs["result"]["logs"][0]["point"]["message"],
        "Card declined"
    );
    cli("observation_source.update", json!({"id":id,"paused":true}));
    assert!(collect(&*db, source, Some("https://shop.test"), None, &event).is_err());
    let board = cli(
        "observation_board.create",
        json!({"title":"My board","widgets":[]}),
    );
    let boards = || {
        call(
            &d,
            &reader,
            Surface::Rest,
            "observation_board.list",
            json!({}),
        )
        .unwrap()
    };
    assert_eq!(boards(), json!([]));
    cli(
        "observation_board.update",
        json!({"id":board["id"],"members":"bob"}),
    );
    assert_eq!(boards()[0]["title"], "My board");
}

#[test]
fn pages_periods_tags_and_bad_data() {
    let store = Store::new();
    let db = store.backend();
    let db = &*db;
    let id = "demo";
    db.insert(SOURCE, id, &Default::default()).unwrap();
    let time = now();
    let push = |at, v: &J| series::append(db, id, &J::Null, v, at, "command");
    for v in 1..=100 {
        push(time-100+v,&json!({"name":"latency","kind":"histogram","value":v,"tags":{"region":"eu","client":(v%3).to_string()}})).unwrap();
    }
    push(
        time - 4_000_000,
        &json!({"name":"latency","kind":"histogram","value":201,"tags":{"region":"eu"}}),
    )
    .unwrap();
    let report=query::run(db,&json!({"hours":1,"queries":[{"aggregate":"p95","group":"tag:region","filter":{"region":"eu"}},{"aggregate":"distinct","distinct":"client"},{"aggregate":"avg"},{"aggregate":"last"}]}),time,false).unwrap();
    let r = &report["results"];
    assert_eq!(r[0]["groups"][0]["value"], 95.);
    assert_eq!(r[0]["previous"], 201.);
    assert_eq!(r[1]["value"], 3.);
    assert_eq!(r[2]["value"], 50.5);
    assert_eq!(r[3]["value"], 100.);
    for bad in [
        json!({"kind":"gauge","name":"x"}),
        json!({"kind":"counter","name":"x","value":-1}),
        json!({"kind":"event","name":"x","url":"sensitive"}),
        json!({"kind":"log","name":"x","message":"oops"}),
    ] {
        assert!(push(time, &bad).is_err());
    }
    assert!(query::run(db, &json!({"hours":9999}), time, false).is_err());
}
