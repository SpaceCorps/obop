//! The commands of the `jobs` module through the dispatcher, on a SQLite job store in memory.

use super::*;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Vault};
use obop_jobs::{JobStore, ManualClock, NewJob, Options, Outcome, SqliteJobs};
use serde_json::{Value as J, json};
use std::time::Duration;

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
    assert_eq!(
        handler_message(call("schedule.get", json!({"id": "a"})).unwrap_err()),
        "record_not_found: no schedule a"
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
    assert_eq!(made["next_slot"], "2026-11-19T04:00:00.000000Z");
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
    assert_eq!(utc["next_slot"], "2026-11-18T11:11:40.000000Z");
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
    // An unknown schedule is `record_not_found`, as for any model, and not the store's words.
    for id in [
        "schedule.get",
        "schedule.pause",
        "schedule.resume",
        "schedule.delete",
    ] {
        let e = r.run(&admin(), id, json!({"id": "feed"})).unwrap_err();
        assert_eq!(
            handler_message(e),
            "record_not_found: no schedule feed",
            "{id}"
        );
    }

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
    // Each event names the timetable (D100 Decision 8); pause adds its reason.
    let detail = |k: &str| {
        r.events()
            .into_iter()
            .find(|(kind, ..)| kind == k)
            .map(|e| e.3)
            .unwrap()
    };
    assert_eq!(detail("schedule_created"), "* * * * * in UTC on queue q");
    assert_eq!(
        detail("schedule_paused"),
        "* * * * * in UTC; reason: the provider asked us to stop"
    );
    assert_eq!(detail("schedule_resumed"), "* * * * * in UTC");
    assert_eq!(detail("schedule_deleted"), "* * * * * in UTC");
}

/// `search` pages like the generated one (D78): `next` while rows remain, `after` continues
/// from it, a cursor of another request or a made-up one is refused, and `aggregate` answers
/// groups. `list` refuses `search`'s arguments. The same with the paging switch on and off.
#[test]
fn search_pages_by_cursor_and_aggregates_like_every_model() {
    for paging in [false, true] {
        let r = rig();
        r.d.query_pushdown().set_paging(paging);
        for (name, queue) in [
            ("a", "q1"),
            ("b", "q2"),
            ("c", "q1"),
            ("d", "q1"),
            ("e", "q2"),
        ] {
            r.ok(
                "schedule.create",
                json!({"name": name, "queue": queue, "kind": "k", "timetable": "@daily"}),
            );
        }
        let order = json!([{"field": "name"}]);
        let mut seen = Vec::new();
        let mut after: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut input = json!({"limit": 2, "order": order});
            if let Some(a) = &after {
                input["after"] = json!(a);
            }
            let page = r.ok("schedule.search", input);
            pages += 1;
            for row in page["rows"].as_array().unwrap() {
                seen.push(row["id"].as_str().unwrap().to_string());
            }
            if pages == 1 {
                assert_eq!(page["total"], 5, "paging {paging}");
            }
            match page["next"].as_str() {
                Some(n) => after = Some(n.to_string()),
                None => {
                    assert!(page["next"].is_null(), "paging {paging}: {page}");
                    break;
                }
            }
            assert!(pages < 10, "paging {paging}: the pages do not end");
        }
        assert_eq!(seen, ["a", "b", "c", "d", "e"], "paging {paging}");
        assert_eq!(pages, 3, "paging {paging}");

        // A made-up cursor and a cursor of another request are refused, not read as page one.
        let bad = r
            .run(
                &admin(),
                "schedule.search",
                json!({"limit": 2, "order": order, "after": "made-up"}),
            )
            .unwrap_err();
        assert!(
            handler_message(bad).starts_with("cursor_invalid"),
            "paging {paging}"
        );
        let first = r.ok("schedule.search", json!({"limit": 2, "order": order}));
        let other = r
            .run(
                &admin(),
                "schedule.search",
                json!({
                    "limit": 2,
                    "order": [{"field": "queue"}],
                    "after": first["next"],
                }),
            )
            .unwrap_err();
        assert!(
            handler_message(other).starts_with("cursor_invalid"),
            "paging {paging}"
        );
        // Another caller cannot continue someone else's cursor.
        let bo = Principal::user("bo", &[ADMIN]);
        let theirs = r
            .run(
                &bo,
                "schedule.search",
                json!({"limit": 2, "order": order, "after": first["next"]}),
            )
            .unwrap_err();
        assert!(
            handler_message(theirs).starts_with("cursor_invalid"),
            "paging {paging}"
        );

        // aggregate answers groups and no rows.
        let groups = r.ok(
            "schedule.search",
            json!({"aggregate": {"group_by": ["queue"], "measures": [{"op": "count"}]}}),
        );
        assert_eq!(groups["rows"], json!([]), "paging {paging}");
        assert_eq!(groups["total"], 5, "paging {paging}");
        assert_eq!(
            groups["groups"].as_array().unwrap().len(),
            2,
            "paging {paging}: {groups}"
        );

        // list answers a plain array and has none of search's arguments.
        let e = r
            .run(&admin(), "schedule.list", json!({"after": first["next"]}))
            .unwrap_err();
        assert!(
            handler_message(e).starts_with("use_search"),
            "paging {paging}"
        );
        let e = r
            .run(
                &admin(),
                "schedule.list",
                json!({"aggregate": {"measures": [{"op": "count"}]}}),
            )
            .unwrap_err();
        assert!(
            handler_message(e).contains("only available on search"),
            "paging {paging}"
        );
        let listed = r.ok(
            "schedule.list",
            json!({"limit": 2, "offset": 1, "order": order}),
        );
        assert_eq!(
            listed,
            json!([
                r.ok("schedule.get", json!({"id": "b"})),
                r.ok("schedule.get", json!({"id": "c"})),
            ])
        );
    }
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
    let model = |n: &str| m.models.iter().find(|x| x.name == n).unwrap();
    for (name, want) in [
        (
            "schedule",
            vec![
                "list", "get", "search", "create", "delete", "pause", "resume",
            ],
        ),
        ("queue", vec!["list", "get", "search", "pause", "resume"]),
        ("job", vec!["list", "get", "search", "revive"]),
    ] {
        let def = model(name);
        let names: Vec<_> = def.all_commands().into_iter().map(|c| c.name).collect();
        for w in want {
            assert!(names.contains(&w), "{name}.{w} is declared");
        }
        // Every command is on every surface (D41: all or none) and needs the one group.
        for c in def.all_commands() {
            assert!(
                c.surfaces.rest && c.surfaces.mcp && c.surfaces.cli,
                "{name}.{}",
                c.name
            );
            assert_eq!(c.permission_group, ADMIN, "{name}.{}", c.name);
        }
    }
    let _ = json!(null);
}

fn seed(r: &Rig) -> (String, String, String) {
    let s = &r.jobstore;
    let waiting = s
        .enqueue(NewJob::new("mail", "send", json!({"to": "box"})).key("w1"))
        .unwrap()
        .id;
    let dead = s
        .enqueue(NewJob::new("sync", "pull", json!({"cursor": 7})).max_attempts(1))
        .unwrap()
        .id;
    let running = s
        .enqueue(NewJob::new("sync", "push", json!({})).priority(5))
        .unwrap()
        .id;
    // `push` runs (priority), `pull` dies.
    let got = s
        .claim(&["sync"], "worker-a", Duration::from_secs(60), 1)
        .unwrap();
    assert_eq!(got[0].job.id, running);
    let got = s
        .claim(&["sync"], "worker-b", Duration::from_secs(60), 1)
        .unwrap();
    s.complete(&got[0], Outcome::permanent("the provider refused for good"))
        .unwrap();
    (waiting, dead, running)
}

#[test]
fn queues_are_listed_with_counts_and_a_queue_is_paused_and_resumed() {
    let r = rig();
    seed(&r);
    let list = r.ok("queue.list", json!({}));
    let by = |n: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == n)
            .cloned()
            .unwrap()
    };
    let (mail, sync) = (by("mail"), by("sync"));
    assert_eq!(
        (
            mail["queued"].clone(),
            mail["running"].clone(),
            mail["dead"].clone(),
            mail["paused"].clone()
        ),
        (json!(1), json!(0), json!(0), json!(false))
    );
    assert_eq!(
        (
            sync["queued"].clone(),
            sync["running"].clone(),
            sync["dead"].clone()
        ),
        (json!(0), json!(1), json!(1))
    );
    assert!(mail["oldest_queued"].is_string());
    assert_eq!(r.ok("queue.search", json!({}))["total"], 2);
    assert_eq!(r.ok("queue.get", json!({"id": "sync"}))["dead"], 1);

    let p = r.ok(
        "queue.pause",
        json!({"id": "mail", "reason": "the mail server is down"}),
    );
    assert_eq!(
        (p["paused"].clone(), p["paused_reason"].clone()),
        (json!(true), json!("the mail server is down"))
    );
    // A paused queue is not claimed; a new job is still accepted.
    r.jobstore
        .enqueue(NewJob::new("mail", "send", json!({})))
        .unwrap();
    assert!(
        r.jobstore
            .claim(&["mail"], "w", Duration::from_secs(60), 5)
            .unwrap()
            .is_empty()
    );
    let back = r.ok("queue.resume", json!({"id": "mail"}));
    assert_eq!(back["paused"], false);
    assert_eq!(
        r.jobstore
            .claim(&["mail"], "w", Duration::from_secs(60), 5)
            .unwrap()
            .len(),
        2
    );
    // A queue nobody has named has no page.
    let e = r
        .run(&admin(), "queue.get", json!({"id": "nope"}))
        .unwrap_err();
    assert!(handler_message(e).contains("no queue nope"));
    // Pausing a queue nothing has used yet is allowed: it exists from then on.
    r.ok("queue.pause", json!({"id": "later"}));
    assert_eq!(r.ok("queue.get", json!({"id": "later"}))["paused"], true);
    // Resuming a queue that does not exist is refused and writes no event.
    let e = r
        .run(&admin(), "queue.resume", json!({"id": "nope"}))
        .unwrap_err();
    assert!(handler_message(e).contains("no queue nope"));

    let mut got: Vec<_> = r
        .events()
        .into_iter()
        .map(|(k, u, a, _)| (k, u, a))
        .filter(|(k, ..)| k.starts_with("queue_"))
        .collect();
    let mut want: Vec<(String, String, String)> = vec![
        ("queue_paused".into(), "mail".into(), "ada".into()),
        ("queue_resumed".into(), "mail".into(), "ada".into()),
        ("queue_paused".into(), "later".into(), "ada".into()),
    ];
    got.sort();
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn jobs_are_listed_by_state_and_a_dead_one_is_revived_with_a_log_entry() {
    let r = rig();
    let (waiting, dead, running) = seed(&r);
    let all = r.ok("job.list", json!({}));
    assert_eq!(all.as_array().unwrap().len(), 3);
    let found = r.ok(
        "job.search",
        json!({"filter": [{"field": "state", "op": "eq", "value": "dead"}]}),
    );
    assert_eq!(found["total"], 1);
    assert_eq!(found["rows"][0]["id"], dead.as_str());
    assert!(
        found["rows"][0]["dead_reason"]
            .as_str()
            .unwrap()
            .contains("provider refused")
    );
    let run = r.ok("job.get", json!({"id": running}));
    assert_eq!(
        (run["state"].clone(), run["lease_owner"].clone()),
        (json!("running"), json!("worker-a"))
    );
    assert!(run["lease_until"].is_string());
    // The payload is there for a jobs administrator, as JSON text.
    assert_eq!(
        r.ok("job.get", json!({"id": dead}))["payload"],
        "{\"cursor\":7}"
    );
    assert_eq!(r.ok("job.get", json!({"id": waiting}))["key"], "w1");

    let back = r.ok("job.revive", json!({"id": dead}));
    assert_eq!(back["state"], "queued");
    assert_eq!(back["failures"], 0);
    let e = r
        .run(&admin(), "job.revive", json!({"id": dead}))
        .unwrap_err();
    assert!(
        handler_message(e).contains("only a dead job can be revived"),
        "a job that is not dead is refused"
    );
    let e = r
        .run(&admin(), "job.get", json!({"id": "nope"}))
        .unwrap_err();
    assert!(handler_message(e).contains("no job nope"));
    // `revive` of an id that names no job answers as `get` does, and logs nothing.
    let e = r
        .run(&admin(), "job.revive", json!({"id": "nope"}))
        .unwrap_err();
    assert_eq!(handler_message(e), "record_not_found: no job nope");
    let revived: Vec<_> = r
        .events()
        .into_iter()
        .filter(|(k, ..)| k == "job_revived")
        .collect();
    assert_eq!(revived.len(), 1);
    assert_eq!(
        (revived[0].1.as_str(), revived[0].2.as_str()),
        (dead.as_str(), "ada")
    );
    assert!(
        revived[0].3.contains("provider refused"),
        "{}",
        revived[0].3
    );
}

#[test]
fn a_list_keeps_every_dead_letter_and_running_job_and_the_newest_of_the_rest() {
    let r = rig();
    for i in 0..3 {
        let id = r
            .jobstore
            .enqueue(NewJob::new("q", "k", json!({"i": i})).max_attempts(1))
            .unwrap()
            .id;
        let c = r
            .jobstore
            .claim(&["q"], "w", Duration::from_secs(60), 1)
            .unwrap();
        assert_eq!(c[0].job.id, id);
        r.jobstore
            .complete(&c[0], Outcome::permanent("no"))
            .unwrap();
    }
    for _ in 0..250 {
        r.jobstore
            .enqueue(NewJob::new("q", "k", json!({})))
            .unwrap();
        let c = r
            .jobstore
            .claim(&["q"], "w", Duration::from_secs(60), 1)
            .unwrap();
        r.jobstore.complete(&c[0], Outcome::Done).unwrap();
        r.clock.advance_ms(1);
    }
    let list = r.ok("job.list", json!({"limit": 1000}));
    let rows = list.as_array().unwrap();
    let state = |s: &str| rows.iter().filter(|j| j["state"] == s).count();
    assert_eq!(
        (state("dead"), state("done")),
        (3, 200),
        "all the dead, the newest 200 done"
    );
}

#[test]
fn without_a_job_store_the_queue_and_job_reads_are_empty_and_the_writes_say_so() {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    let jobs = Jobs::new();
    register(&d, &store, &jobs);
    let mut vault = Vault::new();
    let mut call = |id: &str, input: J| d.call(Surface::Rest, &admin(), &mut vault, id, &v(input));
    for m in ["queue", "job"] {
        assert_eq!(
            call(&format!("{m}.list"), json!({}))
                .unwrap()
                .value
                .to_json(),
            json!([])
        );
        assert_eq!(
            call(&format!("{m}.search"), json!({}))
                .unwrap()
                .value
                .to_json()["total"],
            0
        );
    }
    for (id, input) in [
        ("queue.pause", json!({"id": "q"})),
        ("queue.resume", json!({"id": "q"})),
        ("job.revive", json!({"id": "j"})),
    ] {
        let err = call(id, input).unwrap_err();
        assert!(
            handler_message(err).contains("job store is not started"),
            "{id}"
        );
    }
}

/// The datetime fields are written in the canonical form the readers count (D72): filters,
/// order and the empty test on `next_slot` see the real instants, not an empty value.
#[test]
fn datetime_fields_filter_and_order_by_their_instants() {
    let r = rig();
    // START is 2026-11-18T11:06:40Z: `b` is due at 11:11:40Z, `a` at midnight UTC.
    r.ok(
        "schedule.create",
        json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily", "zone": "UTC"}),
    );
    r.ok(
        "schedule.create",
        json!({"name": "b", "queue": "q", "kind": "k", "timetable": "@every 5m", "zone": "UTC"}),
    );
    let ids = |input: J| -> Vec<String> {
        r.ok("schedule.search", input)["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_string())
            .collect()
    };
    let order = |dir: &str| ids(json!({"order": [{"field": "next_slot", "dir": dir}]}));
    assert_eq!(order("asc"), ["b", "a"]);
    assert_eq!(order("desc"), ["a", "b"]);
    let filter = |op: &str, value: J| {
        ids(json!({
            "filter": [{"field": "next_slot", "op": op, "value": value}],
            "order": [{"field": "next_slot", "dir": "asc"}],
        }))
    };
    assert_eq!(filter("lte", json!("2026-11-18T11:30:00.000000Z")), ["b"]);
    assert_eq!(
        filter("gte", json!("2026-11-18T00:00:00.000000Z")),
        ["b", "a"]
    );
    assert_eq!(filter("is_null", json!(false)), ["b", "a"]);
    assert!(filter("is_null", json!(true)).is_empty());
    // A schedule that has handled no slot has an empty `last_slot`.
    assert_eq!(
        ids(
            json!({"filter": [{"field": "last_slot", "op": "is_null", "value": true}],
                    "order": [{"field": "next_slot", "dir": "asc"}]})
        ),
        ["b", "a"]
    );
    // Every instant a row carries is the canonical text.
    let got = r.ok("schedule.get", json!({"id": "a"}));
    for f in ["next_slot", "recorded_at", "modified_at"] {
        let t = got[f].as_str().unwrap();
        assert_eq!(
            obop_values::Instant::parse(t).unwrap().canonical(),
            t,
            "{f}"
        );
    }
}

#[test]
fn queues_and_jobs_are_not_made_changed_or_removed_by_hand() {
    let r = rig();
    let (_, dead, _) = seed(&r);
    for (id, input) in [
        ("queue.create", json!({"name": "x"})),
        ("queue.update", json!({"id": "mail", "name": "y"})),
        ("queue.delete", json!({"id": "mail"})),
        ("queue.bulk_create", json!({"rows": [{"name": "x"}]})),
        ("job.create", json!({"queue": "q", "kind": "k"})),
        ("job.update", json!({"id": dead.clone(), "state": "done"})),
        ("job.delete", json!({"id": dead.clone()})),
        (
            "job.bulk_create",
            json!({"rows": [{"queue": "q", "kind": "k"}]}),
        ),
    ] {
        let e = r.run(&admin(), id, input).unwrap_err();
        let m = handler_message(e);
        assert!(m.contains("not made") || m.contains("by hand"), "{id}: {m}");
    }
    assert_eq!(
        r.jobstore.get(&dead).unwrap().unwrap().state,
        obop_jobs::State::Dead
    );
    // Nothing went into the record store either.
    assert!(r.store.backend().list("job").unwrap_or_default().is_empty());
    assert!(
        r.store
            .backend()
            .list("queue")
            .unwrap_or_default()
            .is_empty()
    );
}

#[test]
fn queue_and_job_commands_need_jobs_admin_and_an_agent_may_only_pause() {
    let r = rig();
    let (_, dead, _) = seed(&r);
    let nobody = Principal::user("bo", &["base.user"]);
    for (id, input) in [
        ("queue.list", json!({})),
        ("queue.get", json!({"id": "mail"})),
        ("queue.pause", json!({"id": "mail"})),
        ("queue.resume", json!({"id": "mail"})),
        ("job.list", json!({})),
        ("job.get", json!({"id": dead.clone()})),
        ("job.revive", json!({"id": dead.clone()})),
    ] {
        assert!(
            matches!(r.run(&nobody, id, input), Err(CallError::Forbidden(_))),
            "{id} should be forbidden"
        );
    }
    let agent = Principal::agent("ada/agent", &[ADMIN], &[ADMIN]);
    // Stopping is the safe direction.
    let p = r.run(
        &agent,
        "queue.pause",
        json!({"id": "mail", "reason": "agent saw errors"}),
    );
    assert_eq!(p.unwrap()["paused"], true);
    // Starting again, and running a dead job again, are proposals.
    for (id, input) in [
        ("queue.resume", json!({"id": "mail"})),
        ("job.revive", json!({"id": dead.clone()})),
    ] {
        assert!(
            matches!(
                r.run(&agent, id, input),
                Err(CallError::ApprovalRequired { .. })
            ),
            "{id} waits for a person"
        );
    }
    assert!(
        r.jobstore
            .stats()
            .unwrap()
            .iter()
            .find(|q| q.queue == "mail")
            .unwrap()
            .paused
    );
    assert_eq!(
        r.jobstore.get(&dead).unwrap().unwrap().state,
        obop_jobs::State::Dead
    );
}

#[test]
fn the_schedule_model_does_not_write_a_record_when_updated_by_hand() {
    // `update` and `bulk_create` of `schedule` are generated commands; without a handler they
    // would write a record into the record store under a model that is computed.
    let r = rig();
    r.ok(
        "schedule.create",
        json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
    );
    let _ = r.run(
        &admin(),
        "schedule.update",
        json!({"id": "a", "queue": "other"}),
    );
    let _ = r.run(
        &admin(),
        "schedule.bulk_create",
        json!({"rows": [{"name": "b", "queue": "q", "kind": "k", "timetable": "@daily"}]}),
    );
    assert!(
        r.store
            .backend()
            .list("schedule")
            .unwrap_or_default()
            .is_empty()
    );
    assert_eq!(r.jobstore.schedule("a").unwrap().unwrap().queue, "q");
}

#[test]
fn the_module_passes_the_install_gate() {
    let problems: Vec<String> = obop_registry::check_module(&module())
        .into_iter()
        .map(|v| format!("{}: {}", v.path, v.problem))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
}

/// A change that did not happen leaves no event and no new author: resume of a schedule that
/// is running, and pause of one that is paused already.
#[test]
fn pause_and_resume_that_change_nothing_write_no_event() {
    let r = rig();
    r.ok(
        "schedule.create",
        json!({"name": "a", "queue": "q", "kind": "k", "timetable": "@daily"}),
    );
    let kinds = || {
        let mut k: Vec<_> = r.events().into_iter().map(|e| e.0).collect();
        k.sort();
        k
    };
    let resumed = r.ok("schedule.resume", json!({"id": "a"}));
    assert_eq!(resumed["paused"], false);
    assert_eq!(kinds(), ["schedule_created"], "nothing to resume");

    r.ok("schedule.pause", json!({"id": "a", "reason": "first"}));
    let again = r.run(
        &Principal::user("bo", &[ADMIN]),
        "schedule.pause",
        json!({"id": "a", "reason": "second"}),
    );
    let again = again.unwrap();
    assert_eq!(again["paused_by"], "ada", "the first author stands");
    assert_eq!(again["paused_reason"], "first");
    assert_eq!(kinds(), ["schedule_created", "schedule_paused"]);

    r.ok("schedule.resume", json!({"id": "a"}));
    assert_eq!(
        kinds(),
        ["schedule_created", "schedule_paused", "schedule_resumed"]
    );
}

/// A command that reads a record's id is offered on the record, never as one of the whole model,
/// which the back office runs with no id (U030): a pause asks for its reason, and revive is the
/// step from dead to queued.
#[test]
fn commands_that_read_an_id_are_record_actions() {
    let m = module();
    for def in &m.models {
        for c in &def.commands {
            assert!(!c.whole_model, "{}.{} reads an id", def.name, c.name);
            if c.name == "pause" {
                let needs = c.ui.as_ref().map(|u| u.needs.clone()).unwrap_or_default();
                assert_eq!(needs, ["reason"], "{}.pause", def.name);
            }
        }
    }
    let job = m.models.iter().find(|d| d.name == "job").unwrap();
    let revive = job.commands.iter().find(|c| c.name == "revive").unwrap();
    let t = revive.transition.expect("revive moves the state");
    assert_eq!((t.field, t.from, t.to), ("state", Some("dead"), "queued"));
}

/// The heading of a queue is its name, not the date of its oldest waiting job (U048).
#[test]
fn a_queue_is_titled_by_its_name() {
    let m = module();
    let queue = m.models.iter().find(|d| d.name == "queue").unwrap();
    let title = queue.ext.ui.as_ref().and_then(|u| u.title.clone());
    assert_eq!(title.as_deref(), Some("{name}"));
}

/// A queue and a job are refused to everyone when made, changed or removed by hand, and the
/// metadata says so, so that their lists offer neither New nor Import and a record offers no Save,
/// Duplicate or Delete (U031).
#[test]
fn the_metadata_offers_nobody_to_make_change_or_remove_a_queue_or_a_job() {
    let r = rig();
    let meta = r.d.meta(Surface::Rest, &admin());
    let jobs = meta.iter().find(|m| m.id == "jobs").unwrap();
    for name in ["queue", "job"] {
        let m = jobs.models.iter().find(|m| m.name == name).unwrap();
        assert!(!m.can_create, "{name}");
        assert!(!m.can_bulk_create, "{name}");
        assert!(!m.can_update, "{name}");
        assert!(!m.can_delete, "{name}");
    }
    // A schedule is made and removed by hand.
    let s = jobs.models.iter().find(|m| m.name == "schedule").unwrap();
    assert!(s.can_create && s.can_delete);
}

/// What the answering process does with background work, which the Jobs page says in one line
/// (U041). A read: nothing is approved and nothing changes.
#[test]
fn background_work_status_says_what_this_process_does() {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    let jobs = Jobs::new();
    register(&d, &store, &jobs);
    let status = |p: &Principal| {
        d.call(
            Surface::Rest,
            p,
            &mut Vault::new(),
            "background_work.status",
            &v(json!({})),
        )
        .map(|r| r.value.to_json())
    };
    let says = |attached: bool, scheduler: bool, workers: bool, handlers: bool| {
        assert_eq!(
            status(&admin()).unwrap(),
            json!({
                "attached": attached,
                "scheduler": scheduler,
                "workers": workers,
                "handlers": handlers,
            })
        );
    };
    says(false, false, false, false);
    jobs.attach(Arc::new(SqliteJobs::open(":memory:").unwrap()));
    says(true, false, false, false);
    jobs.handles(true);
    jobs.runs(true, true);
    says(true, true, true, true);
    let nobody = Principal::user("bo", &["base.user"]);
    assert!(matches!(status(&nobody), Err(CallError::Forbidden(_))));
    let agent = Principal::agent("ada/agent", &[ADMIN], &[ADMIN]);
    assert_eq!(status(&agent).unwrap()["attached"], true);
    assert!(d.only_reads("background_work.status"));
    assert!(!d.only_reads("queue.pause"));
}
