//! A record's file is read for sending only with the rights to read it and a data class that lets
//! it leave; until then nothing about it is said.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use obop_agent_policy::Rules;
use obop_commands::{
    AgentGate, BlobService, Dispatcher, NoRules, Principal, SendFile, SendFileError, Store,
    Surface, Value, Vault,
};
use obop_registry::{Access, FieldDef, FieldKind, ModelDef, Module};
use obop_storage::blob::{self, BlobBytes, Catalog, MemoryBytes};
use obop_types::DataClass;

const MAX: u64 = 1024 * 1024;
const PDF: &[u8] = b"%PDF-1.4\nfirst\n%%EOF\n";
const OTHER_PDF: &[u8] = b"%PDF-1.4\nsecond\n%%EOF\n";

/// What a damaged store gives back for stored bytes; `None` for a file that is gone.
type Damage = fn(Vec<u8>) -> Option<Vec<u8>>;

/// The byte store of the test: how often it was read, and a switch that damages what it holds.
#[derive(Default)]
struct Watched {
    inner: MemoryBytes,
    reads: AtomicUsize,
    damage: Mutex<Option<Damage>>,
}

impl BlobBytes for Watched {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), String> {
        self.inner.put(key, bytes)
    }
    fn open(&self, key: &str) -> Result<Option<Box<dyn Read + Send>>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let Some(mut found) = self.inner.open(key)? else {
            return Ok(None);
        };
        let Some(damage) = *self.damage.lock().unwrap() else {
            return Ok(Some(found));
        };
        let mut bytes = Vec::new();
        found.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        Ok(damage(bytes).map(|b| Box::new(std::io::Cursor::new(b)) as Box<dyn Read + Send>))
    }
    fn delete(&self, key: &str) -> Result<bool, String> {
        self.inner.delete(key)
    }
    fn keys(&self) -> Result<Vec<String>, String> {
        self.inner.keys()
    }
}

fn file(name: &'static str, class: DataClass) -> FieldDef {
    FieldDef::new(name, "d", class, false, "t.user").kind(FieldKind::File(0))
}

fn model(name: &'static str, read_group: &'static str, fields: Vec<FieldDef>) -> ModelDef {
    ModelDef {
        name,
        description: "d",
        read_group,
        write_group: read_group,
        access: None,
        fields,
        commands: vec![],
        ext: Default::default(),
    }
}

fn module() -> Module {
    let title = || FieldDef::new("title", "d", DataClass::None, false, "t.user");
    let letter = model(
        "letter",
        "t.user",
        vec![
            title(),
            file("plain", DataClass::None),
            file("internal", DataClass::Internal),
            file("staff", DataClass::ConfidentialHr),
            file("health", DataClass::SpecialCategory),
            file("money", DataClass::Financial),
            file("key", DataClass::Secret),
            FieldDef::new("person", "d", DataClass::Internal, true, "t.user")
                .kind(FieldKind::File(0)),
            FieldDef::new("managed", "d", DataClass::None, false, "t.manager")
                .kind(FieldKind::File(0)),
        ],
    );
    // Row rules: a person reads their own records, a manager all.
    let mut doc = model(
        "doc",
        "t.user",
        vec![
            title(),
            FieldDef::new("owner", "d", DataClass::None, false, "t.user"),
            file("attachment", DataClass::Internal),
        ],
    );
    doc.access = Some(Access {
        own: Some("owner"),
        see_all: vec!["t.manager"],
        ..Access::default()
    });
    let vault = model(
        "vault",
        "t.keeper",
        vec![
            FieldDef::new("paper", "d", DataClass::None, false, "t.keeper")
                .kind(FieldKind::File(0)),
        ],
    );
    Module {
        id: "t".into(),
        name: "T".into(),
        models: vec![letter, doc, vault],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: Default::default(),
    }
}

struct Env {
    d: Arc<Dispatcher>,
    files: Arc<BlobService>,
    store: Store,
    bytes: Arc<Watched>,
}

fn env() -> Env {
    let (d, store) = (Arc::new(Dispatcher::new()), Store::new());
    let bytes = Arc::new(Watched::default());
    let catalog = Catalog::new(store.backend(), bytes.clone());
    let store = store.with_blobs(Arc::new(catalog));
    d.register_crud(&module(), &store);
    Env {
        files: d.blob_service().unwrap(),
        d,
        store,
        bytes,
    }
}

const ALL: [&str; 3] = ["t.user", "t.manager", "t.keeper"];

/// Who may do everything the tests set up.
fn owner() -> Principal {
    Principal::user("ann", &ALL)
}

fn plain_user(id: &str) -> Principal {
    Principal::user(id, &["t.user"])
}

impl Env {
    fn upload(&self, p: &Principal, target: &str, bytes: &[u8], name: &str) -> String {
        self.files
            .upload(p, target, "application/pdf", name, bytes)
            .unwrap()
            .id
    }

    /// A record of `model` made by `p` with `fields`.
    fn create(&self, p: &Principal, model: &str, fields: &[(&str, &str)]) -> String {
        let input = Value::Map(
            fields
                .iter()
                .map(|(k, v)| (k.to_string(), Value::text(v)))
                .collect::<BTreeMap<_, _>>(),
        );
        let made = self
            .d
            .call(
                Surface::Rest,
                p,
                &mut Vault::new(),
                &format!("{model}.create"),
                &input,
            )
            .unwrap();
        match made.value {
            Value::Map(m) => match &m["id"] {
                Value::Text(id) => id.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    /// A record of `model` that holds `bytes` in `field` under `name`.
    fn holding(&self, model: &str, field: &str, bytes: &[u8], name: &str) -> String {
        let p = owner();
        let blob = self.upload(&p, &format!("{model}.{field}"), bytes, name);
        self.create(&p, model, &[(field, &blob)])
    }

    fn send(&self, p: &Principal, reference: &str) -> Result<SendFile, SendFileError> {
        self.files.file_for_sending(p, reference, MAX)
    }

    /// Refused as `wanted`, without a byte read.
    fn refuses(&self, p: &Principal, reference: &str, wanted: SendFileError) {
        let before = self.bytes.reads.load(Ordering::SeqCst);
        assert_eq!(self.send(p, reference), Err(wanted), "{reference}");
        assert_eq!(
            self.bytes.reads.load(Ordering::SeqCst),
            before,
            "{reference}"
        );
    }
}

#[test]
fn a_file_of_a_record_the_caller_reads_is_given_whole() {
    let e = env();
    let id = e.holding("letter", "internal", PDF, "Offer 7.pdf");
    let got = e
        .send(&plain_user("bo"), &format!("letter/{id}/internal"))
        .unwrap();
    assert_eq!(got.name, "Offer 7.pdf");
    assert_eq!(got.content_type, "application/pdf");
    assert_eq!(got.hash, blob::id_of(PDF));
    assert_eq!(got.bytes, PDF);
}

#[test]
fn the_model_group_the_field_group_and_the_row_rules_are_required() {
    let e = env();
    let bo = plain_user("bo");
    let nobody = Principal::user("zed", &["x.other"]);

    let letter = e.holding("letter", "plain", PDF, "a.pdf");
    e.refuses(
        &nobody,
        &format!("letter/{letter}/plain"),
        SendFileError::NotFound,
    );

    // The model's group.
    let paper = e.holding("vault", "paper", PDF, "b.pdf");
    let reference = format!("vault/{paper}/paper");
    e.refuses(&bo, &reference, SendFileError::NotFound);
    assert!(e.send(&owner(), &reference).is_ok());

    // The field's group.
    let managed = e.holding("letter", "managed", PDF, "c.pdf");
    let reference = format!("letter/{managed}/managed");
    e.refuses(&bo, &reference, SendFileError::NotFound);
    assert!(e.send(&owner(), &reference).is_ok());

    // The row rules: another person's record answers like a missing one.
    let p = plain_user("cat");
    let blob = e.upload(&p, "doc.attachment", PDF, "cat.pdf");
    let doc = e.create(&p, "doc", &[("owner", "cat"), ("attachment", &blob)]);
    let reference = format!("doc/{doc}/attachment");
    assert_eq!(e.send(&p, &reference).unwrap().name, "cat.pdf");
    e.refuses(&bo, &reference, SendFileError::NotFound);
    e.refuses(
        &bo,
        "doc/no-such-record/attachment",
        SendFileError::NotFound,
    );
    assert!(e.send(&owner(), &reference).is_ok(), "sees all");
}

#[test]
fn a_caller_with_a_weak_sign_in_holds_no_group() {
    let e = env();
    let id = e.holding("letter", "plain", PDF, "a.pdf");
    let mut p = owner();
    p.mfa_limited = true;
    e.refuses(&p, &format!("letter/{id}/plain"), SendFileError::NotFound);
}

#[test]
fn an_agent_is_refused_a_field_whose_class_is_kept_from_agents() {
    let e = env();
    let agent = Principal::agent("bot", &["t.user"], &["t.user"]);
    for field in ["staff", "health", "money", "key"] {
        let id = e.holding("letter", field, PDF, "a.pdf");
        e.refuses(
            &agent,
            &format!("letter/{id}/{field}"),
            SendFileError::Refused,
        );
    }
    // What an agent may see (also masked) it may have sent.
    for field in ["plain", "internal", "person"] {
        let id = e.holding("letter", field, PDF, "a.pdf");
        let got = e.send(&agent, &format!("letter/{id}/{field}")).unwrap();
        assert_eq!(got.bytes, PDF, "{field}");
    }
}

#[test]
fn a_secret_file_is_sent_by_nobody_and_other_classes_by_people() {
    let e = env();
    let bo = plain_user("bo");
    let id = e.holding("letter", "key", PDF, "a.pdf");
    e.refuses(&bo, &format!("letter/{id}/key"), SendFileError::Refused);
    e.refuses(
        &owner(),
        &format!("letter/{id}/key"),
        SendFileError::Refused,
    );
    for field in ["staff", "health", "money"] {
        let id = e.holding("letter", field, PDF, "a.pdf");
        assert!(
            e.send(&bo, &format!("letter/{id}/{field}")).is_ok(),
            "{field}"
        );
    }
}

#[test]
fn the_name_comes_from_the_record_s_own_hold_only() {
    let e = env();
    // The same bytes under two names in two records.
    let first = e.holding("letter", "plain", PDF, "Salaries.pdf");
    let second = e.holding("letter", "internal", PDF, "Menu.pdf");
    let bo = plain_user("bo");
    assert_eq!(
        e.send(&bo, &format!("letter/{second}/internal"))
            .unwrap()
            .name,
        "Menu.pdf"
    );
    assert_eq!(
        e.send(&bo, &format!("letter/{first}/plain")).unwrap().name,
        "Salaries.pdf"
    );

    // Without a hold of its own the record has no name to give: none is borrowed.
    let hash = blob::id_of(PDF);
    let owners = e.store.blobs().info(&hash).unwrap().unwrap().owners;
    let mine = owners.iter().find(|o| o.record == second).unwrap();
    e.store.blobs().detach(&hash, mine).unwrap();
    let got = e.send(&bo, &format!("letter/{second}/internal")).unwrap();
    assert_eq!(got.name, "letter-internal.pdf");
}

#[test]
fn bytes_that_are_not_what_the_record_names_are_refused() {
    let e = env();
    let id = e.holding("letter", "plain", PDF, "a.pdf");
    let reference = format!("letter/{id}/plain");
    let ann = owner();
    assert!(e.send(&ann, &reference).is_ok());

    *e.bytes.damage.lock().unwrap() = Some(|mut b| {
        b[10] ^= 1;
        Some(b)
    });
    assert_eq!(e.send(&ann, &reference), Err(SendFileError::Damaged));
    // Gone from the store.
    *e.bytes.damage.lock().unwrap() = Some(|_| None);
    assert_eq!(e.send(&ann, &reference), Err(SendFileError::Damaged));
    *e.bytes.damage.lock().unwrap() = None;
    assert!(e.send(&ann, &reference).is_ok());
}

#[test]
fn what_cannot_be_sent_says_why() {
    let e = env();
    let ann = owner();
    let empty = e.create(&ann, "letter", &[("title", "no file")]);
    e.refuses(&ann, &format!("letter/{empty}/plain"), SendFileError::Empty);
    for reference in [
        "letter",
        "letter/x",
        "letter//plain",
        "/x/plain",
        "letter/x/",
        "letter/x/title",
        "letter/x/nothing",
        "nothing/x/plain",
    ] {
        e.refuses(&ann, reference, SendFileError::NotAFileField);
    }
    let blob = e.upload(&ann, "letter.plain", OTHER_PDF, "big.pdf");
    let id = e.create(&ann, "letter", &[("plain", &blob)]);
    let reference = format!("letter/{id}/plain");
    let max = OTHER_PDF.len() as u64 - 1;
    assert_eq!(
        e.files.file_for_sending(&ann, &reference, max),
        Err(SendFileError::TooLarge(max))
    );
    assert!(e.files.file_for_sending(&ann, &reference, max + 1).is_ok());
}

/// The settings for AI agents, as the test sets them.
struct Settings(Mutex<Result<Rules, NoRules>>);

impl AgentGate for Settings {
    fn rules(&self, _: &Principal) -> Result<Rules, NoRules> {
        self.0.lock().unwrap().clone()
    }
}

#[test]
fn an_agent_gets_no_file_from_an_app_that_the_settings_close_to_it() {
    let e = env();
    let id = e.holding("letter", "plain", PDF, "a.pdf");
    let reference = format!("letter/{id}/plain");
    let settings = Arc::new(Settings(Mutex::new(Ok(Rules::default()))));
    e.d.set_agent_gate(settings.clone());
    let set = |rules| *settings.0.lock().unwrap() = rules;
    let bot = Principal::agent("bot", &["t.user"], &["t.user"]);
    assert!(e.send(&bot, &reference).is_ok());

    set(Ok(Rules {
        apps_off: ["t".to_string()].into(),
        ..Rules::default()
    }));
    // Nothing is told about the record: a missing one answers the same.
    e.refuses(&bot, &reference, SendFileError::Refused);
    e.refuses(&bot, "letter/no-such-record/plain", SendFileError::Refused);
    // The settings are about agents only.
    assert!(e.send(&plain_user("bo"), &reference).is_ok());

    // The person the agent acts for may not use AI.
    set(Err(NoRules::Refused("not for this person".into())));
    e.refuses(&bot, &reference, SendFileError::Refused);
    // Settings that could not be read are no permission.
    let busy = "the store is busy".to_string();
    set(Err(NoRules::Unread(busy.clone())));
    e.refuses(&bot, &reference, SendFileError::Storage(busy));

    // Another app closed and the lowest level: an agent still reads here.
    set(Ok(Rules {
        apps_off: ["other".to_string()].into(),
        ..Rules::at(0)
    }));
    assert!(e.send(&bot, &reference).is_ok());
}
