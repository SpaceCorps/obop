//! The gates of a layout conversion (D104 Decision 9, D73) against a real PostgreSQL server: the
//! data decides first and no mode relaxes it, the gates are those of a migration run, a model that
//! holds no records needs none, a receipt belongs to one plan, and the ledger row is written in
//! the transaction of the swap. Each test returns early, saying so, when `OBOP_TEST_POSTGRES_URL`
//! is not set.

use super::*;
use crate::pgadmin::FakeServer;
use crate::schedule::FakeClock;
use obop_storage::testing::TestDb;
use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
use obop_storage::{Fields, LayoutDirection, LayoutPlan};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

const KEY: &str = "f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0";
/// 2026-10-25T12:00:00Z.
const T0: u64 = 1_792_929_600;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "obop-layout-gates-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ring() -> KeyRing {
    KeyRing::from_secrets(KEY, &[]).unwrap()
}

fn keys() -> Keys {
    Keys::from_ring(ring())
}

fn f(v: serde_json::Value) -> Fields {
    v.as_object().unwrap().clone()
}

fn spec(model: &str) -> TypedSpec {
    TypedSpec::new(
        model,
        IdType::Text,
        IdDefault::None,
        vec![
            TypedField::new("name", PgType::Text),
            TypedField::new("qty", PgType::Integer),
            TypedField::new(
                "amount",
                PgType::NumericPs {
                    precision: 12,
                    scale: 2,
                },
            ),
        ],
        vec![],
    )
    .unwrap()
}

fn seed(b: &dyn Backend, model: &str, n: usize) {
    for i in 1..=n {
        b.insert(
            model,
            &format!("r{i}"),
            &f(json!({"name": format!("n{i}"), "qty": i, "amount": "1.50"})),
        )
        .unwrap();
    }
}

fn gate(b: &Arc<dyn Backend>, url: &str, clock: &Arc<FakeClock>, mode: Mode) -> Gate {
    Gate {
        backend: b.clone(),
        ring: ring(),
        blobs: None,
        server: Some(Arc::new(FakeServer::well_configured())),
        clock: clock.clone(),
        options: Options {
            mode,
            actor: "operator".into(),
            backup_dir: None,
            backup_file: None,
            keys: keys(),
            receipt: None,
            window: false,
            disk_attested: false,
            url: url.into(),
            lock_wait: Duration::from_secs(5),
            window_rows: None,
        },
        steps: None,
        module_steps: Vec::new(),
        module_login: None,
        module_links: Default::default(),
        module_backup: None,
    }
}

fn names(v: &[String]) -> String {
    v.join("\n")
}

fn table_exists(db: &TestDb, name: &str) -> bool {
    postgres::Client::connect(db.url(), postgres::NoTls)
        .unwrap()
        .query_one("SELECT to_regclass($1::text) IS NOT NULL", &[&name])
        .unwrap()
        .get(0)
}

fn backup_now(b: &Arc<dyn Backend>, dir: &Dir, sub: &str, clock: &FakeClock) -> PathBuf {
    let s = Settings::new(dir.0.join(sub), keys());
    PathBuf::from(
        schedule::take(b, None, 0, &s, "manual", clock)
            .unwrap()
            .backup
            .path,
    )
}

fn receipt_for(
    g: &Gate,
    plan: &LayoutPlan,
    backup: &Path,
    scratch: &TestDb,
    out: &Path,
    model: &str,
) -> LayoutRehearsal {
    let row = g
        .backend
        .layout_status()
        .unwrap()
        .into_iter()
        .find(|r| r.model == model)
        .unwrap();
    let r = layout_rehearse(&LayoutRehearseOptions {
        model: model.into(),
        spec: row.spec,
        module: row.module,
        backup: backup.to_path_buf(),
        keys: keys(),
        scratch: Scratch::Url {
            url: scratch.url().to_string(),
            keep: false,
        },
        avoid: Some(g.options.url.clone()),
        plan: plan.clone(),
    })
    .unwrap();
    std::fs::write(
        out,
        r.receipt(g.clock.now()).sign(&ring()).unwrap().to_string(),
    )
    .unwrap();
    r
}

macro_rules! need_db {
    () => {
        match TestDb::new() {
            Some(d) => d,
            None => {
                eprintln!("skipped: set OBOP_TEST_POSTGRES_URL to run against PostgreSQL");
                return;
            }
        }
    };
}

#[test]
fn layout_gates_are_d73s_and_an_empty_model_needs_none() {
    let db = need_db!();
    let b = obop_storage::open(db.url()).unwrap();
    seed(&*b, "gl_a", 5);
    b.layout_set(&spec("gl_a"), "test").unwrap();
    let clock = Arc::new(FakeClock::at(T0));
    let g = gate(&b, db.url(), &clock, Mode::Strict);
    // A dry run lists what would refuse a real run, and writes nothing.
    let ran = g
        .layout_run("gl_a", LayoutDirection::Apply, true, &mut |_| {})
        .unwrap();
    let refused = names(&ran.would_refuse);
    for n in ["plan_stored", "backup", "rehearsal", "disk_database"] {
        assert!(refused.contains(n), "{n}: {refused}");
    }
    assert!(ran.done.is_none() && !table_exists(&db, "gl_a"));
    assert_eq!(g.migrator().ledger().unwrap().len(), 0);
    let e = g
        .layout_run("gl_a", LayoutDirection::Apply, false, &mut |_| {})
        .unwrap_err();
    assert!(
        e.contains("not allowed to run") && e.contains("backup"),
        "{e}"
    );
    assert!(!table_exists(&db, "gl_a"));
    // The window: above the limit the swap names a maintenance window.
    let mut small = gate(&b, db.url(), &clock, Mode::Strict);
    small.options.window_rows = Some(3);
    let ran = small
        .layout_run("gl_a", LayoutDirection::Apply, true, &mut |_| {})
        .unwrap();
    assert!(names(&ran.would_refuse).contains("window"));
    small.options.window = true;
    let ran = small
        .layout_run("gl_a", LayoutDirection::Apply, true, &mut |_| {})
        .unwrap();
    assert!(!names(&ran.would_refuse).contains("window:"));
    // A model that holds no records needs no backup, plan or rehearsal: nothing can be lost. It
    // is pending because this process may not make its table.
    let never = obop_storage::open_options(
        db.url(),
        &obop_storage::OpenOptions {
            pool: None,
            ddl: obop_storage::Ddl::Never,
        },
    )
    .unwrap();
    never.layout_set(&spec("gl_empty"), "test").unwrap();
    assert!(!table_exists(&db, "gl_empty"));
    let gn = gate(&never, db.url(), &clock, Mode::Strict);
    let ran = gn
        .layout_run("gl_empty", LayoutDirection::Apply, false, &mut |_| {})
        .unwrap();
    assert_eq!(ran.done.as_ref().map(|d| d.records), Some(0));
    assert!(ran.backup.is_none() && table_exists(&db, "gl_empty"));
    assert!(ran.checks.iter().any(|c| c.name == "gates"));
}

#[test]
fn the_data_decides_first_and_no_mode_relaxes_it() {
    let db = need_db!();
    let b = obop_storage::open(db.url()).unwrap();
    seed(&*b, "gl_a", 3);
    b.insert(
        "gl_a",
        "bad",
        &f(json!({"name": "x", "qty": "not a number"})),
    )
    .unwrap();
    b.layout_set(&spec("gl_a"), "test").unwrap();
    let clock = Arc::new(FakeClock::at(T0));
    let g = gate(&b, db.url(), &clock, Mode::Relaxed);
    let e = g
        .layout_run("gl_a", LayoutDirection::Apply, false, &mut |_| {})
        .unwrap_err();
    assert!(e.contains("layout_data"), "{e}");
    assert!(!e.contains("not a number"), "no value in a message: {e}");
    let ran = g
        .layout_run("gl_a", LayoutDirection::Apply, true, &mut |_| {})
        .unwrap();
    assert!(names(&ran.would_refuse).contains("layout_data"));
    assert!(describe_plan(&ran.plan).contains("bad qty"));
    assert!(!table_exists(&db, "gl_a"));
}

#[test]
fn the_full_path_apply_and_revert_under_the_gates_of_a_migration_run() {
    let db = need_db!();
    let scratch = need_db!();
    let dir = Dir::new();
    let b = obop_storage::open(db.url()).unwrap();
    seed(&*b, "gl_a", 6);
    b.layout_set(&spec("gl_a"), "test").unwrap();
    let clock = Arc::new(FakeClock::at(T0));
    let mut g = gate(&b, db.url(), &clock, Mode::Strict);
    g.options.disk_attested = true;
    // plan, store it, back up, rehearse on a copy, run.
    let plan = g.layout_plan("gl_a", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{}", describe_plan(&plan));
    g.layout_store_plan(&plan).unwrap();
    let backup = backup_now(&b, &dir, "b1", &clock);
    let receipt = dir.0.join("receipt.json");
    let r = receipt_for(&g, &plan, &backup, &scratch, &receipt, "gl_a");
    assert!(r.passed, "{}", r.render());
    assert_eq!(r.records, 6);
    assert!(r.render().contains("round_trip"));
    g.options.backup_file = Some(backup.clone());
    g.options.receipt = Some(receipt.clone());
    // One more record: the plan is another plan, and the receipt is not for it.
    b.insert("gl_a", "late", &f(json!({"name": "late"})))
        .unwrap();
    let e = g
        .layout_run("gl_a", LayoutDirection::Apply, false, &mut |_| {})
        .unwrap_err();
    assert!(e.contains("plan_stored") || e.contains("rehearsal"), "{e}");
    assert!(!table_exists(&db, "gl_a"));
    b.delete("gl_a", "late").unwrap();
    let ran = g
        .layout_run("gl_a", LayoutDirection::Apply, false, &mut |_| {})
        .unwrap();
    let done = ran.done.unwrap();
    assert_eq!(done.records, 6);
    assert!(table_exists(&db, "gl_a"));
    assert_eq!(ran.backup.as_ref().map(|x| x.path.clone()), Some(backup));
    // The ledger row came with the swap, and the ledger is clean.
    let rows = obop_migrate::ledger::read_all(&*b).unwrap();
    let row = rows
        .iter()
        .find(|r| r.id.starts_with("layout/gl_a/") && r.id.ends_with("apply"))
        .expect("a ledger row of the swap");
    assert_eq!(row.module, "storage");
    assert!(row.backup_id.is_some());
    assert!(g.migrator().verify().unwrap().ok());
    // The way back is under the same gates.
    let rplan = g.layout_plan("gl_a", LayoutDirection::Revert).unwrap();
    assert_eq!(rplan.records, 6);
    g.options.receipt = Some(receipt);
    let e = g
        .layout_run("gl_a", LayoutDirection::Revert, false, &mut |_| {})
        .unwrap_err();
    assert!(e.contains("plan_stored"), "{e}");
    g.layout_store_plan(&rplan).unwrap();
    let backup2 = backup_now(&b, &dir, "b2", &clock);
    let receipt2 = dir.0.join("receipt2.json");
    let r2 = receipt_for(&g, &rplan, &backup2, &scratch, &receipt2, "gl_a");
    assert!(r2.passed, "{}", r2.render());
    g.options.backup_file = Some(backup2);
    g.options.receipt = Some(receipt2);
    let ran = g
        .layout_run("gl_a", LayoutDirection::Revert, false, &mut |_| {})
        .unwrap();
    assert_eq!(ran.done.unwrap().records, 6);
    assert!(!table_exists(&db, "gl_a"));
    assert!(g.migrator().verify().unwrap().ok());
    assert!(
        obop_migrate::ledger::read_all(&*b)
            .unwrap()
            .iter()
            .any(|r| r.id.ends_with("revert"))
    );
}

/// OR-47 (a) and the owner's ruling of 2026-12-04: a required `json` field (a NOT NULL column) that
/// holds a JSON null on some records converts, and the rehearsal, which compares the digest of the
/// export before the swap, after it and after the way back, passes: the digest counts the null key.
#[test]
fn a_rehearsal_of_a_model_with_a_required_json_field_holding_json_null_passes_on_equal_digests() {
    let db = need_db!();
    let scratch = need_db!();
    let dir = Dir::new();
    let b = obop_storage::open(db.url()).unwrap();
    let mut meta = TypedField::new("meta", PgType::Jsonb);
    meta.not_null = true;
    let spec = TypedSpec::new(
        "gl_j",
        IdType::Text,
        IdDefault::None,
        vec![TypedField::new("name", PgType::Text), meta],
        vec![],
    )
    .unwrap();
    for (i, meta) in [
        serde_json::Value::Null,
        json!({"a": [1, null]}),
        serde_json::Value::Null,
        json!(5),
    ]
    .iter()
    .enumerate()
    {
        b.insert(
            "gl_j",
            &format!("r{i}"),
            &f(json!({"name": format!("n{i}"), "meta": meta})),
        )
        .unwrap();
    }
    b.layout_set(&spec, "test").unwrap();
    let clock = Arc::new(FakeClock::at(T0));
    let mut g = gate(&b, db.url(), &clock, Mode::Strict);
    g.options.disk_attested = true;
    let plan = g.layout_plan("gl_j", LayoutDirection::Apply).unwrap();
    assert!(plan.clean(), "{}", describe_plan(&plan));
    g.layout_store_plan(&plan).unwrap();
    let backup = backup_now(&b, &dir, "b1", &clock);
    let receipt = dir.0.join("receipt.json");
    let r = receipt_for(&g, &plan, &backup, &scratch, &receipt, "gl_j");
    assert!(r.passed, "{}", r.render());
    assert_eq!(r.records, 4);
    // The digest before the swap counts the null key of the required field.
    let keep = spec.null_keeping_fields();
    assert_eq!(keep, vec!["meta".to_string()]);
    let with = export_digest(&*b, "gl_j", &keep).unwrap();
    let without = export_digest(&*b, "gl_j", &[]).unwrap();
    assert_ne!(with.digest, without.digest, "the null key is counted");
    g.options.backup_file = Some(backup);
    g.options.receipt = Some(receipt);
    let ran = g
        .layout_run("gl_j", LayoutDirection::Apply, false, &mut |_| {})
        .unwrap();
    assert_eq!(ran.done.unwrap().records, 4);
    assert!(table_exists(&db, "gl_j"));
    // The records of the model are the same after the swap (the whole export also holds the
    // ledger row the swap wrote, so the digest of the whole database is not compared here).
    let mut rows = Vec::new();
    b.export(100, &mut |batch| {
        rows.extend(batch.iter().filter(|(m, _, _)| m == "gl_j").cloned());
        Ok(())
    })
    .unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].2.get("meta"), Some(&serde_json::Value::Null));
    assert_eq!(rows[2].2.get("meta"), Some(&serde_json::Value::Null));
    assert_eq!(rows[3].2["meta"], json!(5));
}
