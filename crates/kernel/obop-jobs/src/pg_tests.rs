//! The shared tests against PostgreSQL, and the tests that are PostgreSQL's own: the fence guard
//! and its privileges, the schema. They run when `OBOP_TEST_POSTGRES_URL` names a server and say
//! so on stderr when it does not.

use crate::conformance::{Rig, START, shared_tests};
use crate::schedule_conformance::schedule_tests;
use crate::scoped_conformance::scoped_tests;
use crate::{
    Claim, Grants, JobError, JobStore, ManualClock, NewJob, Options, Outcome, PgJobs, State,
    schema_digest,
};
use obop_storage::Ddl;
use obop_storage::testing::TestDb;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn rig() -> Option<Rig> {
    let db = TestDb::new()?;
    let url = db.url().to_string();
    // Make the schema once, so that the stores that follow only open.
    PgJobs::open(&url, Ddl::IfMissing).unwrap();
    Some(Rig::new(
        move |o: Options| {
            Arc::new(PgJobs::open_with(&url, Ddl::IfMissing, o).unwrap()) as Arc<dyn JobStore>
        },
        10_000,
        db,
    ))
}

shared_tests!(rig());
schedule_tests!(rig());
scoped_tests!(rig());

const LEASE: Duration = Duration::from_secs(30);

fn with_probe(db: &TestDb) {
    db.connect()
        .batch_execute("CREATE TABLE probe (note TEXT NOT NULL)")
        .unwrap();
}

fn probe_notes(db: &TestDb) -> Vec<String> {
    db.connect()
        .query("SELECT note FROM probe ORDER BY note", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect()
}

fn store(db: &TestDb, clock: &Arc<ManualClock>) -> Arc<PgJobs> {
    Arc::new(
        PgJobs::open_with(
            db.url(),
            Ddl::IfMissing,
            Options::default().with_clock(clock.clone()),
        )
        .unwrap(),
    )
}

fn take(s: &PgJobs, owner: &str) -> Claim {
    let got = s.claim(&[], owner, LEASE, 1).unwrap();
    assert_eq!(got.len(), 1, "{owner} should get the job");
    got.into_iter().next().unwrap()
}

#[test]
fn a_fenced_old_holders_guarded_write_is_refused() {
    let Some(db) = TestDb::new() else { return };
    with_probe(&db);
    let clock = Arc::new(ManualClock::new(START));
    let s = store(&db, &clock);
    s.enqueue(NewJob::new("q", "k", json!({}))).unwrap();
    let old = take(&s, "old");
    clock.advance_ms(31_000);
    let new = take(&s, "new");
    assert_eq!((old.fence, new.fence), (1, 2));

    let mut c = db.connect();
    // The old holder: the guard refuses, so its write is never made.
    let mut tx = c.transaction().unwrap();
    assert_eq!(PgJobs::guard(&mut tx, &old), Err(JobError::LeaseLost));
    tx.rollback().unwrap();
    // The current holder passes and writes.
    let mut tx = c.transaction().unwrap();
    PgJobs::guard(&mut tx, &new).unwrap();
    tx.execute(
        "INSERT INTO probe (note) VALUES ($1)",
        &[&"from the new holder"],
    )
    .unwrap();
    tx.commit().unwrap();
    assert_eq!(probe_notes(&db), ["from the new holder"]);
    // A job that is finished passes no guard either.
    s.complete(&new, Outcome::Done).unwrap();
    let mut tx = c.transaction().unwrap();
    assert_eq!(PgJobs::guard(&mut tx, &new), Err(JobError::LeaseLost));
}

#[test]
fn a_takeover_does_not_pass_a_holder_that_holds_the_guard() {
    let Some(db) = TestDb::new() else { return };
    with_probe(&db);
    let clock = Arc::new(ManualClock::new(START));
    let s = store(&db, &clock);
    s.enqueue(NewJob::new("q", "k", json!({}))).unwrap();
    let old = take(&s, "old");

    // The holder passes the guard and is in the middle of its write when the lease runs out.
    let mut c = db.connect();
    let mut tx = c.transaction().unwrap();
    PgJobs::guard(&mut tx, &old).unwrap();
    tx.execute(
        "INSERT INTO probe (note) VALUES ($1)",
        &[&"from the old holder"],
    )
    .unwrap();
    clock.advance_ms(31_000);
    // A takeover cannot pass: the job's row is held, so the claim skips it.
    let other = store(&db, &clock);
    assert!(other.claim(&[], "new", LEASE, 10).unwrap().is_empty());
    tx.commit().unwrap();
    // After the commit the write is in, and only then can the job be taken over.
    assert_eq!(probe_notes(&db), ["from the old holder"]);
    let new = other.claim(&[], "new", LEASE, 10).unwrap();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].fence, 2);
    // The old holder, back from its write, finds it has lost the job.
    assert_eq!(s.complete(&old, Outcome::Done), Err(JobError::LeaseLost));
}

#[test]
fn a_restricted_role_can_run_the_guard_and_nothing_more() {
    let Some(mut db) = TestDb::new() else { return };
    let role_url = db.role("guard_only", "NOSUPERUSER").unwrap();
    let role = db.role_name("guard_only");
    let clock = Arc::new(ManualClock::new(START));
    let s = store(&db, &clock);
    s.enqueue(NewJob::new("q", "k", json!({"secret": "data"})))
        .unwrap();
    let claim = take(&s, "w");

    // With no grant the role cannot see the schema at all.
    let mut r = obop_storage::tls::connect(&role_url).unwrap();
    {
        let mut tx = r.transaction().unwrap();
        assert!(
            PgJobs::guard(&mut tx, &claim).is_err(),
            "no grant, no guard"
        );
    }

    s.grant(&role, Grants::Guard).unwrap();
    {
        let mut tx = r.transaction().unwrap();
        PgJobs::guard(&mut tx, &claim).unwrap();
        tx.rollback().unwrap();
    }

    // And nothing more: it cannot read the payload, change the state, the fence or the lease,
    // add or remove a job, or touch the other tables or the schema.
    for sql in [
        "SELECT payload FROM obop_jobs.job",
        "SELECT * FROM obop_jobs.job",
        "UPDATE obop_jobs.job SET state = 'dead'",
        "UPDATE obop_jobs.job SET fence = 99",
        "UPDATE obop_jobs.job SET lease_until_ms = 0",
        "DELETE FROM obop_jobs.job",
        "INSERT INTO obop_jobs.queue (name) VALUES ('x')",
        "SELECT * FROM obop_jobs.job_run",
        "SELECT * FROM obop_jobs.queue",
        "SELECT * FROM obop_jobs.schedule",
        "SELECT * FROM obop_jobs.schedule_fire",
        "DELETE FROM obop_jobs.schedule",
        "CREATE TABLE obop_jobs.mine (a int)",
    ] {
        let mut tx = r.transaction().unwrap();
        assert!(
            tx.batch_execute(sql).is_err(),
            "the guard role could run: {sql}"
        );
    }
    // The one column it may write is read by nothing: the job is as it was.
    r.batch_execute("UPDATE obop_jobs.job SET guard = 1")
        .unwrap();
    let j = s.get(&claim.job.id).unwrap().unwrap();
    assert_eq!((j.fence, j.state), (1, State::Running));
    assert_eq!(j.payload, json!({"secret": "data"}));
}

/// D100 Decision 6 gives the guard's grant so that a module's own SQL role can run the guard. D99
/// (module-owned SQL, S1) refuses that today: the grant is a privilege outside the module's own
/// schema, so the start-up check of the module pool finds it and the pool does not open. This test
/// pins the conflict until the owner rules on Q210; when the check learns to allow exactly this
/// grant, the refusal below turns into an open pool and this test says so.
#[test]
fn the_guard_grant_on_a_module_group_stops_the_module_pool() {
    use obop_storage::modsql::{ModuleSqlConfig, ModuleSqlPool, group_role_of, provision};
    /// The group belongs to the server, not to the test database: it goes after the database,
    /// also when the test fails.
    struct World {
        db: Option<TestDb>,
        group: String,
    }
    impl Drop for World {
        fn drop(&mut self) {
            let admin = self.db.as_ref().map(|d| d.admin_url().to_string());
            self.db.take();
            if let Some(url) = admin
                && let Ok(mut c) = obop_storage::tls::connect(&url)
            {
                let _ = c.batch_execute(&format!("DROP ROLE IF EXISTS \"{}\"", self.group));
            }
        }
    }
    let Some(mut db) = TestDb::new() else { return };
    let login_url = db
        .role(
            "modsql",
            "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS",
        )
        .unwrap();
    let login = db.role_name("modsql");
    let group = group_role_of(&login, "notes").unwrap();
    let w = World {
        db: Some(db),
        group: group.clone(),
    };
    let db = w.db.as_ref().unwrap();
    let clock = Arc::new(ManualClock::new(START));
    let s = store(db, &clock);
    provision(db.url(), &login, &["notes".to_string()]).unwrap();
    let modules = ["notes".to_string()];
    let cfg = ModuleSqlConfig::new(&login_url);
    ModuleSqlPool::open(&cfg, &modules).expect("as provisioned the module pool opens");

    s.grant(&group, Grants::Guard).unwrap();
    let e = ModuleSqlPool::open(&cfg, &modules).unwrap_err();
    assert!(
        e.contains(&group) && e.contains("obop_jobs.job") && e.contains("outside its own schema"),
        "the check names the group and the job table: {e}"
    );

    // Taken back, the pool opens again: nothing else of the guard's grant is in the way.
    db.connect()
        .batch_execute(&format!(
            "REVOKE SELECT (id, fence, state), UPDATE (guard) ON obop_jobs.job FROM \"{group}\";              REVOKE USAGE ON SCHEMA obop_jobs FROM \"{group}\""
        ))
        .unwrap();
    ModuleSqlPool::open(&cfg, &modules).expect("without the guard's grant the pool opens");
}

#[test]
fn the_runtime_grant_lets_a_role_run_the_store() {
    let Some(mut db) = TestDb::new() else { return };
    let role_url = db.role("runtime", "NOSUPERUSER").unwrap();
    let role = db.role_name("runtime");
    let owner = PgJobs::open(db.url(), Ddl::IfMissing).unwrap();
    owner.grant(&role, Grants::Runtime).unwrap();
    // The role opens without DDL rights, finds the schema, and works.
    let s = PgJobs::open(&role_url, Ddl::Never).unwrap();
    let id = s.enqueue(NewJob::new("q", "k", json!({}))).unwrap().id;
    let c = s.claim(&[], "w", LEASE, 1).unwrap();
    assert_eq!(c[0].job.id, id);
    s.complete(&c[0], Outcome::Done).unwrap();
    // Schedules too: make one, let its slot pass, fire it and read the log.
    s.create_schedule(crate::NewSchedule::new("tick", "q", "k", "@every 1s"))
        .unwrap();
    std::thread::sleep(Duration::from_millis(1_200));
    let fired = s.fire_due(10).unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(s.fires("tick", 10).unwrap().len(), 1);
    s.delete_schedule("tick").unwrap();
    // It does not own the objects, so it cannot grant, and a role name is checked.
    assert!(s.grant("someone", Grants::Guard).is_err());
    assert!(matches!(
        owner.grant("Robert'; DROP", Grants::Guard),
        Err(JobError::Invalid(_))
    ));
}

#[test]
fn a_missing_schema_is_an_error_without_ddl_permission() {
    let Some(db) = TestDb::new() else { return };
    let Err(e) = PgJobs::open(db.url(), Ddl::Never) else {
        panic!("opened a database with no schema")
    };
    assert!(e.to_string().contains("obop_jobs is missing"), "{e}");
    // And it issued no DDL.
    let made: bool = db
        .connect()
        .query_one("SELECT to_regnamespace('obop_jobs') IS NOT NULL", &[])
        .unwrap()
        .get(0);
    assert!(!made);
    PgJobs::open(db.url(), Ddl::IfMissing).unwrap();
    PgJobs::open(db.url(), Ddl::Never).unwrap();
    // Making it again changes nothing.
    PgJobs::open(db.url(), Ddl::IfMissing).unwrap();
}

#[test]
fn processes_that_start_together_make_the_schema_once() {
    let Some(db) = TestDb::new() else { return };
    let url = db.url().to_string();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let url = url.clone();
            std::thread::spawn(move || PgJobs::open(&url, Ddl::IfMissing).map(|_| ()))
        })
        .collect();
    for h in handles {
        h.join().unwrap().expect("a starter failed");
    }
}

#[test]
fn the_schema_digest_is_pinned() {
    // Edited SQL must not reach a database unannounced: change this value together with a new
    // ledger step that carries the change.
    assert_eq!(
        schema_digest(),
        "c16b9670c866112f9d003c54c181395885377b7685a694e683ce82f23fad0637"
    );
}
