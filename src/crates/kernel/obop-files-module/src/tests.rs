mod fake_drive;

use super::*;
use obop_commands::{Principal, Surface, Vault};
use obop_connectors::{Config, Runtime, SecretBox};
use obop_storage::blob::NewBlob;

struct World {
    d: Arc<Dispatcher>,
    store: Store,
    places: Arc<FilePlaces>,
    rt: Arc<Runtime>,
}

fn world() -> World {
    let d = Arc::new(Dispatcher::new());
    let store = Store::new();
    let rt = Runtime::new(
        store.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            public_url: None,
            allow_loopback: true,
            ..Config::default()
        },
    );
    let places = FilePlaces::new(rt.clone());
    store.routes().attach(places.clone());
    register(&d, &store, &places, &store.routes());
    World {
        d,
        store,
        places,
        rt,
    }
}

impl World {
    fn call(&self, cmd: &str, id: &str) -> Result<J, String> {
        let input = Value::map([("id", Value::text(id))]);
        self.d
            .call(
                Surface::Rest,
                &Principal::user("ada", &[ADMIN]),
                &mut Vault::new(),
                &format!("{PLACE}.{cmd}"),
                &input,
            )
            .map(|r| r.value.to_json())
            .map_err(|e| format!("{e:?}"))
    }
    /// What the Google Drive page leaves behind after a sign-in and the choice of the team drive.
    fn connect_drive(&self, scope: &str) {
        let b = self.store.backend();
        let policy = json!({
            "provider": DRIVE, "enabled": true, "oauth_client_id": "client",
            "oauth_client_secret": self.rt.seal_client_secret("GOCSPX-secret"),
            "workspace_id": fake_drive::SHARED, "workspace_name": "SpaceCorps team",
        });
        let tokens = json!({"access_token": "old", "refresh_token": "1//refresh", "scope": scope});
        let conn = json!({
            "name": "Google Drive", "provider": DRIVE, "owner_scope": "instance",
            "state": "connected", "config": json!({"account": "team@example.com"}).to_string(),
            "oauth_tokens": SecretBox::for_tests()
                .seal(obop_connectors::runtime::PURPOSE_OAUTH, &tokens.to_string()),
        });
        for (model, id, v) in [
            ("provider_policy", "p1", policy),
            ("connection", "c1", conn),
        ] {
            let J::Object(f) = v else { unreachable!() };
            b.insert(model, id, &f).unwrap();
        }
    }
    fn upload(&self, text: &str) -> String {
        let new = NewBlob {
            filename: format!("{text}.txt"),
            content_type: "text/plain".into(),
            uploader: "ada".into(),
            ..NewBlob::default()
        };
        self.store.blobs().put(text.as_bytes(), new).unwrap().id
    }
    fn text(&self, id: &str) -> Vec<u8> {
        self.store.blobs().read_all(id, 1000).unwrap().unwrap()
    }
    fn connect_s3(&self, id: &str, state: &str, endpoint: &str) {
        let v = json!({
            "name": "Our bucket", "provider": S3_PROVIDER, "owner_scope": "instance", "state": state,
            "config": json!({"endpoint": endpoint, "bucket": "files"}).to_string(),
            "credentials": SecretBox::for_tests().seal(
                obop_connectors::runtime::PURPOSE_CREDENTIALS,
                &json!({"access_key_id": "AK", "secret_access_key": "SK-very-secret"}).to_string(),
            ),
        });
        let J::Object(f) = v else { unreachable!() };
        self.store.backend().insert("connection", id, &f).unwrap();
    }
}

#[test]
fn the_metadata_passes_the_install_gate() {
    let found = obop_registry::check_module(&module());
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_fresh_instance_keeps_files_in_obop_and_offers_what_is_connected() {
    let w = world();
    let own = w.call("get", OWN).unwrap();
    assert_eq!(
        (&own["in_use"], &own["state"]),
        (&json!(true), &json!("ready"))
    );
    let drive = w.call("get", DRIVE).unwrap();
    assert_eq!(drive["state"], "not_connected");
    let e = w.call("use", DRIVE).unwrap_err();
    assert!(e.contains("workspace drive"), "{e}");
    w.connect_s3("s1", "connected", "http://127.0.0.1:9");
    w.connect_s3("s2", "revoked", "http://127.0.0.1:9");
    let s3 = w.call("get", "s1").unwrap();
    assert_eq!(
        (&s3["kind"], &s3["detail"]),
        (&json!("s3"), &json!("files"))
    );
    assert!(w.call("get", "s2").is_err());
    assert!(!format!("{:?}", w.places.list().unwrap()).contains("very-secret"));
}

#[test]
fn a_place_that_fails_its_check_is_not_taken_into_use() {
    let w = world();
    w.connect_s3("s1", "paused", "http://127.0.0.1:9");
    let e = w.call("use", "s1").unwrap_err();
    assert!(e.contains("paused"), "{e}");
    assert_eq!(w.places.settings().unwrap().active(), OWN);
    // Uploads go on as before.
    w.store.blobs().put(b"x", NewBlob::default()).unwrap();
    assert!(
        w.call("move_files", "s1")
            .unwrap_err()
            .contains("choose this one first")
    );
}

#[test]
fn a_place_that_was_disconnected_says_so_and_no_file_reads_as_missing() {
    let w = world();
    w.connect_s3("s1", "revoked", "http://127.0.0.1:9");
    let J::Object(f) = json!({"active": "s1", "used": "s1"}) else {
        unreachable!()
    };
    let b = w.store.backend();
    b.insert(SETTINGS, "instance", &f).unwrap();
    let J::Object(meta) = json!({"size": 1}) else {
        unreachable!()
    };
    let id = obop_storage::blob::id_of(b"x");
    b.insert("obop_blob", &id, &meta).unwrap();
    let e = w.store.blobs().read(&id).err().unwrap();
    assert!(e.contains("revoked"), "{e}");
    assert!(w.store.blobs().put(b"y", NewBlob::default()).is_err());
    // Back to obop is always possible.
    w.call("use", OWN).unwrap();
    w.store.blobs().put(b"y", NewBlob::default()).unwrap();
}

const FILES_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

/// The owner's case: the team's shared drive, connected on the Google Drive page, keeps the files.
#[test]
fn files_go_to_the_team_drive_and_can_come_back() {
    let (drive, base) = fake_drive::Drive::start();
    obop_connectors::drive::use_endpoints(Some(obop_connectors::drive::Endpoints {
        auth_url: format!("{base}/auth"),
        token_url: format!("{base}/token"),
        api_base: base,
    }))
    .unwrap();
    let w = world();
    let old = w.upload("before");

    // A sign-in that only reads is told what to do, and nothing changes.
    w.connect_drive("https://www.googleapis.com/auth/drive.readonly");
    let e = w.call("use", DRIVE).unwrap_err();
    assert!(e.contains("only allows reading"), "{e}");
    let b = w.store.backend();
    b.delete("provider_policy", "p1").unwrap();
    b.delete("connection", "c1").unwrap();
    w.connect_drive(FILES_SCOPE);

    let place = w.call("use", DRIVE).unwrap();
    assert_eq!(place["in_use"], true);
    assert_eq!(place["detail"], "team@example.com, SpaceCorps team");
    let folder = drive.files().remove(0);
    assert_eq!(folder.meta["name"], "obop files");
    assert_eq!(folder.meta["parents"][0], fake_drive::SHARED);
    assert_eq!(drive.files().len(), 1, "the test file of the check is gone");

    // New files go there under their names; the older one still opens from obop.
    let new = w.upload("after");
    let up = drive.files().remove(1);
    assert_eq!(up.meta["name"], "after.txt");
    assert_eq!(up.meta["parents"][0], folder.id.as_str());
    assert_eq!(up.data, b"after");
    assert_eq!(w.text(&new), b"after");
    assert_eq!(w.text(&old), b"before");

    let r = w.call("move_files", DRIVE).unwrap();
    assert_eq!((&r["moved"], &r["left"]), (&json!(1), &json!(0)));
    assert_eq!(drive.files().len(), 3);
    assert_eq!(w.text(&old), b"before");

    // Another process with the same database (a backup, a second server) finds them too.
    let other = Store::over(w.store.backend());
    let rt = Runtime::new(
        other.backend(),
        Arc::new(Dispatcher::new()),
        SecretBox::for_tests(),
        Config {
            public_url: None,
            allow_loopback: true,
            ..Config::default()
        },
    );
    other.routes().attach(FilePlaces::new(rt));
    assert_eq!(
        other.blobs().read_all(&old, 1000).unwrap().unwrap(),
        b"before"
    );

    // And back: the Drive is asked until everything has come home, then its folder is forgotten.
    w.call("use", OWN).unwrap();
    assert_eq!(w.text(&new), b"after");
    assert_eq!(w.call("get", DRIVE).unwrap()["older_files"], true);
    let r = w.call("move_files", OWN).unwrap();
    assert_eq!((&r["moved"], &r["left"]), (&json!(2), &json!(0)));
    assert_eq!(drive.files().len(), 1, "only the folder is left");
    assert_eq!(w.text(&new), b"after");
    assert_eq!(w.places.settings().unwrap().drive_folder, "");

    let kinds: Vec<String> = b
        .list("security_event")
        .unwrap()
        .iter()
        .map(|(_, e)| e["kind"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(kinds.iter().filter(|k| *k == "file_place_used").count(), 2);
    assert_eq!(kinds.iter().filter(|k| *k == "files_moved").count(), 2);
}

#[test]
fn a_bucket_on_a_private_address_is_refused() {
    let w = world();
    w.connect_s3("s1", "connected", "https://10.0.0.7");
    let e = w.call("check", "s1").unwrap_err();
    assert!(e.contains("the endpoint is refused"), "{e}");
}

/// The whole path of a Microsoft 365 site: the application signs in to its tenant, the site is
/// checked and chosen, files go there and come back, and a refused secret is an error.
#[test]
fn files_go_to_a_microsoft_site_and_can_come_back() {
    use base64::Engine as _;
    use obop_blob_graph::fake;
    use obop_connectors::catalog::{AppOnlyDef, provider};
    const TENANT: &str = "11111111-2222-4333-8444-555555555555";
    let part = |v: J| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
    let soon = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let graph: fake::W = Arc::default();
    graph.lock().unwrap().good_token = format!(
        "{}.{}.sig",
        part(json!({"alg": "none"})),
        part(json!({"tid": TENANT, "exp": soon}))
    );
    let base = fake::serve(graph.clone());
    // The catalogue's own entry, with the stand-in where Microsoft is.
    let mut p = provider("microsoft_files").unwrap();
    p.allowed_hosts = vec!["127.0.0.1"];
    p.app_only = Some(AppOnlyDef {
        authority: Box::leak(base.clone().into_boxed_str()),
        scope: Box::leak(format!("{base}/.default").into_boxed_str()),
    });
    let d = Arc::new(Dispatcher::new());
    let store = Store::new();
    let rt = Runtime::with_providers(
        store.backend(),
        d.clone(),
        SecretBox::for_tests(),
        Config {
            public_url: None,
            allow_loopback: true,
            ..Config::default()
        },
        vec![p, provider(DRIVE).unwrap()],
        None,
    );
    let places = FilePlaces::new(rt.clone());
    store.routes().attach(places.clone());
    register(&d, &store, &places, &store.routes());
    let w = World {
        d,
        store,
        places,
        rt,
    };
    let sealed =
        w.rt.seal_credentials(json!({"client_secret": "very-secret"}).as_object().unwrap());
    let J::Object(conn) = json!({
        "name": "Team site", "provider": "microsoft_files", "owner_scope": "instance",
        "state": "connected", "credentials": sealed,
        "config": json!({"site": "https://contoso.sharepoint.com/sites/Team",
            "tenant_id": TENANT, "client_id": "app-1"}).to_string(),
    }) else {
        unreachable!()
    };
    w.store.backend().insert("connection", "m1", &conn).unwrap();

    let old = w.upload("before");
    let row = w.call("get", "m1").unwrap();
    assert_eq!(row["kind"], "microsoft");
    assert_eq!(row["detail"], "https://contoso.sharepoint.com/sites/Team");
    w.call("use", "m1").unwrap();
    let new = w.upload("after");
    let there = |name: &str| {
        let g = graph.lock().unwrap();
        g.files.keys().filter(|k| k.ends_with(name)).count()
    };
    assert_eq!((there("/after.txt"), there("/before.txt")), (1, 0));
    assert_eq!(there("check.txt"), 0, "the test file is gone");
    assert_eq!(w.call("move_files", "m1").unwrap()["left"], 0);
    assert_eq!(there("/before.txt"), 1);
    assert_eq!(
        (w.text(&old), w.text(&new)),
        (b"before".to_vec(), b"after".to_vec())
    );

    // Microsoft no longer takes the application: that is an error, never a missing file.
    let good = std::mem::replace(&mut graph.lock().unwrap().good_token, "x.y.z".into());
    assert!(w.store.blobs().read(&new).is_err());
    graph.lock().unwrap().good_token = good;

    w.call("use", OWN).unwrap();
    assert_eq!(w.call("move_files", OWN).unwrap()["left"], 0);
    assert_eq!((there("/before.txt"), there("/after.txt")), (0, 0));
    assert_eq!(w.text(&new), b"after");
}

/// Each command of a place reads its id, so the record offers it, not the list, which the back
/// office runs with no id (U030).
#[test]
fn the_commands_of_a_place_are_record_actions() {
    for def in &module().models {
        for c in &def.commands {
            assert!(!c.whole_model, "{}.{} reads an id", def.name, c.name);
        }
    }
}
