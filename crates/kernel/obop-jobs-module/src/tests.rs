//! The commands of the `jobs` module through the dispatcher, on a SQLite job store in memory.

use super::*;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Vault};
use obop_jobs::{ManualClock, Options, SqliteJobs};
use serde_json::{Value as J, json};

const START: u64 = 1_795_000_000_000;

struct Rig {
    d: Arc<Dispatcher>,
    store: Store,
    jobstore: Arc<SqliteJobs>,
    clock: Arc<ManualClock>,
}

fn rig() -> Rig {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    let jobs = Jobs::new();
    register(&d, &store, &jobs);
    let clock = Arc::new(ManualClock::new(START));
    let jobstore = Arc::new(
        SqliteJobs::open_with(":memory:", Options::default().with_clock(clock.clone())).unwrap(),
    );
    jobs.attach(jobstore.clone());
    Rig {
        d,
        store,
        jobstore,
        clock,
    }
}

fn admin() -> Principal {
    Principal::user("ada", &[ADMIN])
}

fn v(j: J) -> Value {
    Value::from_json(&j)
}

impl Rig {
    fn run(&self, p: &Principal, id: &str, input: J) -> Result<J, CallError> {
        let mut vault = Vault::new();
        self.d
            .call(Surface::Rest, p, &mut vault, id, &v(input))
            .map(|r| r.value.to_json())
    }

    fn ok(&self, id: &str, input: J) -> J {
        self.run(&admin(), id, input)
            .unwrap_or_else(|e| panic!("{id}: {e:?}"))
    }

    fn events(&self) -> Vec<(String, String, String, String)> {
        let b = self.store.backend();
        let mut rows = b.list("security_event").unwrap_or_default();
        rows.sort_by(|a, c| a.0.cmp(&c.0));
        rows.into_iter()
            .map(|(_, f)| {
                let s = |k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                (s("kind"), s("user"), s("actor"), s("detail"))
            })
            .collect()
    }
}

fn handler_message(e: CallError) -> String {
    match e {
        CallError::Handler(m) => m,
        other => format!("{other:?}"),
    }
}

#[test]
fn without_a_job_store_the_reads_are_empty_and_the_writes_say_so() {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    let jobs = Jobs::new();
    register(&d, &store, &jobs);
    assert!(!jobs.attached());
    let mut vault = Vault::new();
    let mut call = |id: &str, input: J| d.call(Surface::Rest, &admin(), &mut vault, id, &v(input));
    // The back office and the command palette read every model: no error there.
    assert_eq!(
        call("schedule.list", json!({})).unwrap().value.to_json(),
        json!([])
    );
    assert_eq!(
        call("schedule.search", json!({})).unwrap().value.to_json()["total"],
        0
    );
    assert!(
        handler_message(call("schedule.get", json!({"id": "a"})).unwrap_err())
            .contains("no schedule")
    );
    for (id, input) in [
        (
            "schedule.create",
            json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
        ),
        ("schedule.pause", json!({"id": "a"})),
        ("schedule.resume", json!({"id": "a"})),
        ("schedule.delete", json!({"id": "a"})),
    ] {
        let err = call(id, input).unwrap_err();
        assert!(
            handler_message(err).contains("job store is not started"),
            "{id}"
        );
    }
}

#[test]
fn create_list_get_search_in_the_instance_zone() {
    let r = rig();
    r.d.set_zones(
        obop_values::Zones::new(Arc::new(obop_values::ZoneDb::bundled()), "Europe/Stockholm")
            .unwrap(),
    );
    let made = r.ok(
        "schedule.create",
        json!({
            "name": "health.daily",
            "queue": "health",
            "kind": "summary",
            "timetable": "0  5 * * *",
            "payload": "{\"scope\": \"all\"}",
            "missed": "catch_up",
            "grace_seconds": 120,
        }),
    );
    assert_eq!(made["id"], "health.daily");
    assert_eq!(
        made["zone"], "Europe/Stockholm",
        "the instance's zone when none is named"
    );
    assert_eq!(made["timetable"], "0 5 * * *");
    assert_eq!(made["missed"], "catch_up");
    assert_eq!(made["grace_seconds"], 120);
    assert_eq!(made["paused"], false);
    // START is 2026-11-18T11:06:40Z; the next 05:00 in Stockholm is 04:00Z the day after.
    assert_eq!(made["next_slot"], "2026-11-19T04:00:00Z");
    assert_eq!(made["payload"], "{\"scope\":\"all\"}");

    let got = r.ok("schedule.get", json!({"id": "health.daily"}));
    assert_eq!(got["queue"], "health");
    let list = r.ok("schedule.list", json!({}));
    assert_eq!(list.as_array().unwrap().len(), 1);
    let found = r.ok(
        "schedule.search",
        json!({"filter": [{"field": "queue", "op": "eq", "value": "health"}]}),
    );
    assert_eq!(found["total"], 1);
    let none = r.ok(
        "schedule.search",
        json!({"filter": [{"field": "queue", "op": "eq", "value": "other"}]}),
    );
    assert_eq!(none["total"], 0);
    // An explicit zone wins.
    let utc = r.ok(
        "schedule.create",
        json!({"name": "u", "queue": "q", "kind": "k", "timetable": "@every 5m", "zone": "UTC"}),
    );
    assert_eq!(utc["zone"], "UTC");
    assert_eq!(utc["next_slot"], "2026-11-18T11:11:40Z");
}

#[test]
fn bad_input_is_refused_with_a_reason_and_makes_nothing() {
    let r = rig();
    let base = |k: &str, val: J| {
        let mut j = json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"});
        j[k] = val;
        j
    };
    for (what, input, needle) in [
        (
            "a timetable",
            base("timetable", json!("61 * * * *")),
            "minute",
        ),
        (
            "a zone",
            base("zone", json!("Mars/Base")),
            "not a time zone",
        ),
        (
            "a policy",
            base("missed", json!("whenever")),
            "skip or catch_up",
        ),
        ("a payload", base("payload", json!("{oops")), "not JSON"),
        ("a grace", base("grace_seconds", json!(-1)), "grace_seconds"),
        ("a name", base("name", json!("Bad Name")), "schedule name"),
    ] {
        let e = r.run(&admin(), "schedule.create", input).unwrap_err();
        let m = handler_message(e);
        assert!(m.contains(needle), "{what}: {m}");
    }
    assert!(r.jobstore.schedules().unwrap().is_empty());
    assert!(
        r.events().is_empty(),
        "nothing was changed, nothing is logged"
    );
    // A second create with a taken name.
    r.ok(
        "schedule.create",
        json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
    );
    let e = r
        .run(
            &admin(),
            "schedule.create",
            json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
        )
        .unwrap_err();
    assert!(handler_message(e).contains("exists"));
}

#[test]
fn pause_resume_delete_and_the_security_log() {
    let r = rig();
    r.ok(
        "schedule.create",
        json!({"name": "feed", "queue": "q", "kind": "k", "timetable": "* * * * *", "zone": "UTC"}),
    );
    let p = r.ok(
        "schedule.pause",
        json!({"id": "feed", "reason": "the provider asked us to stop"}),
    );
    assert_eq!(p["paused"], true);
    assert_eq!(p["paused_by"], "ada");
    assert_eq!(p["paused_reason"], "the provider asked us to stop");
    // The scheduler skips it while it is paused.
    r.clock.advance_ms(10 * 60_000);
    assert!(r.jobstore.fire_due(10).unwrap().is_empty());
    let back = r.ok("schedule.resume", json!({"id": "feed"}));
    assert_eq!(back["paused"], false);
    let gone = r.ok("schedule.delete", json!({"id": "feed"}));
    assert_eq!(gone["id"], "feed");
    assert!(r.jobstore.schedule("feed").unwrap().is_none());
    // Unknown schedule.
    let e = r
        .run(&admin(), "schedule.pause", json!({"id": "feed"}))
        .unwrap_err();
    assert!(handler_message(e).contains("no such"));

    // The log orders by the second and then at random, so compare the set of events.
    let mut kinds: Vec<_> = r
        .events()
        .into_iter()
        .map(|(kind, user, actor, _)| (kind, user, actor))
        .collect();
    kinds.sort();
    let want = |k: &str| (k.to_string(), "feed".to_string(), "ada".to_string());
    assert_eq!(
        kinds,
        [
            want("schedule_created"),
            want("schedule_deleted"),
            want("schedule_paused"),
            want("schedule_resumed"),
        ]
    );
    let paused: Vec<_> = r
        .events()
        .into_iter()
        .filter(|(kind, ..)| kind == "schedule_paused")
        .collect();
    assert!(paused[0].3.contains("the provider asked us to stop"));
}

#[test]
fn only_jobs_admin_and_platform_admin_may_use_the_commands() {
    let r = rig();
    r.ok(
        "schedule.create",
        json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
    );
    let nobody = Principal::user("bo", &["base.user"]);
    for (id, input) in [
        ("schedule.list", json!({})),
        ("schedule.get", json!({"id": "a"})),
        (
            "schedule.create",
            json!({"name": "b", "queue": "q", "kind": "k", "timetable": "@daily"}),
        ),
        ("schedule.pause", json!({"id": "a"})),
        ("schedule.resume", json!({"id": "a"})),
        ("schedule.delete", json!({"id": "a"})),
    ] {
        assert!(
            matches!(
                r.run(&nobody, id, input.clone()),
                Err(CallError::Forbidden(_))
            ),
            "{id} should be forbidden"
        );
    }
    assert_eq!(r.jobstore.schedules().unwrap().len(), 1, "nothing changed");
    // The instance administrator holds every group.
    let root = Principal::user("root", &[ADMIN_GROUP]);
    assert!(r.run(&root, "schedule.list", json!({})).is_ok());
}

#[test]
fn an_agent_may_pause_but_resume_and_delete_wait_for_a_person() {
    let r = rig();
    r.ok(
        "schedule.create",
        json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
    );
    let agent = Principal::agent("ada/agent", &[ADMIN], &[ADMIN]);
    // Stopping is the safe direction: no approval.
    let p = r.run(
        &agent,
        "schedule.pause",
        json!({"id": "a", "reason": "agent saw errors"}),
    );
    assert_eq!(p.unwrap()["paused_by"], "ada/agent");
    // Starting again and deleting are proposals.
    let plan = |id: &str| match r.run(&agent, id, json!({"id": "a"})) {
        Err(CallError::ApprovalRequired { plan_id }) => plan_id,
        other => panic!("{id}: expected a plan, got {other:?}"),
    };
    let resume = plan("schedule.resume");
    let delete = plan("schedule.delete");
    assert!(
        r.jobstore.schedule("a").unwrap().unwrap().paused,
        "not resumed yet"
    );
    let mut vault = Vault::new();
    r.d.approve(&admin(), &mut vault, &resume).unwrap();
    assert!(!r.jobstore.schedule("a").unwrap().unwrap().paused);
    r.d.approve(&admin(), &mut vault, &delete).unwrap();
    assert!(r.jobstore.schedule("a").unwrap().is_none());
}

#[test]
fn the_module_declares_its_surface_in_the_registry() {
    let m = module();
    assert_eq!(m.id, "jobs");
    assert_eq!(m.permission_groups(), vec![ADMIN]);
    let def = &m.models[0];
    let names: Vec<_> = def.all_commands().into_iter().map(|c| c.name).collect();
    for want in [
        "list", "get", "search", "create", "delete", "pause", "resume",
    ] {
        assert!(names.contains(&want), "{want} is declared");
    }
    // Every command is on every surface (D41: all or none).
    for c in def.all_commands() {
        assert!(
            c.surfaces.rest && c.surfaces.mcp && c.surfaces.cli,
            "{}",
            c.name
        );
        assert_eq!(c.permission_group, ADMIN, "{}", c.name);
    }
    let _ = json!(null);
}
