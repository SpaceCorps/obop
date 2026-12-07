//! The tests of the module itself, over every store the testkit starts: the commands work, the
//! module is on every surface, and its source names no table of obop.

use example_visits::{
    ACCOUNT, BOOK, COUNTS, COUNTS_QUEUE, DAILY, ID, INSPECTION_SITE, LOADER, NIGHTLY, PUBLISH,
    QUEUE, READER, Visits,
};
use obop::Build;
use obop::testkit::{self, assert_surface_parity, check_all_modules};
use obop_commands::{Principal, Value};
use std::path::Path;
use std::time::Duration;

fn build() -> Build {
    Build::stock().module(Visits)
}

fn tally(app: &obop::app::App, store: &str) -> i64 {
    let answer = testkit::call(app, "site_visit.tally", Value::Map(Default::default()))
        .unwrap_or_else(|e| panic!("{store}: {e}"));
    match answer {
        Value::Map(m) => match m.get("tally") {
            Some(Value::Int(n)) => *n,
            other => panic!("{store}: tally answered {other:?}"),
        },
        other => panic!("{store}: tally answered {other:?}"),
    }
}

/// A PostgreSQL database is shared with every other test, so the count is only compared as "at
/// least one more": another test may add a visit between the two calls.
#[test]
fn a_visit_is_created_read_back_and_counted_on_every_store() {
    testkit::in_each_store(&build(), |store, app| {
        let before = tally(app, store);
        let created = testkit::call(
            app,
            "site_visit.create",
            Value::map([
                ("site", Value::text("Harbour road 4")),
                ("visited_on", Value::text("2026-03-02")),
            ]),
        )
        .unwrap_or_else(|e| panic!("{store}: {e}"));
        let Value::Map(created) = created else {
            panic!("{store}: create answered {created:?}")
        };
        let id = created
            .get("id")
            .cloned()
            .unwrap_or_else(|| panic!("{store}: no id"));
        let read = testkit::call(app, "site_visit.get", Value::map([("id", id)]))
            .unwrap_or_else(|e| panic!("{store}: {e}"));
        let Value::Map(read) = read else {
            panic!("{store}: get answered {read:?}")
        };
        assert_eq!(
            read.get("site"),
            Some(&Value::text("Harbour road 4")),
            "{store}"
        );
        assert!(tally(app, store) > before, "{store}");
    });
}

#[test]
fn a_visit_needs_a_site() {
    let app = obop::app::App::in_memory(&build()).unwrap();
    let refused = testkit::call(
        &app,
        "site_visit.create",
        Value::map([("note", Value::text("x"))]),
    );
    assert!(refused.is_err(), "a visit without a site was created");
}

#[test]
fn the_module_is_on_every_surface_and_passes_the_install_gate() {
    let app = obop::app::App::in_memory(&build()).unwrap();
    assert!(app.modules.iter().any(|m| m.id == ID));
    assert_surface_parity(&app);
    let gate = check_all_modules(&app);
    gate.assert_passes();
    // The licence is the customer's own, and the gate says so once, as a warning that does not
    // fail it, only when the licence is a proprietary one: this one is a named licence.
    assert!(gate.warnings.is_empty(), "{:?}", gate.warnings);
}

#[test]
fn the_source_of_the_module_names_no_table_of_obop() {
    testkit::assert_sources_clean(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}

/// D100 Decision 12, end to end: the schedule the module declares is declared by the scheduler,
/// fires at its slot (06:00 in Stockholm), the module's handler runs the job on a worker with the
/// module's own context and books a visit, and the module reads the run back through its own jobs
/// handle.
#[test]
fn the_daily_schedule_books_an_inspection_through_the_modules_handler() {
    let app = obop::app::App::in_memory(&build()).unwrap();
    let before = tally(&app, "memory");
    let rig = testkit::start_jobs(&app).unwrap();
    let mine = rig.module(ID);
    let schedules = mine.schedules().unwrap();
    assert_eq!(schedules.len(), 2);
    let daily = schedules.iter().find(|s| s.id == DAILY).unwrap();
    assert_eq!(daily.zone, "Europe/Stockholm");
    assert!(daily.declared);
    assert!(mine.last_done(QUEUE, BOOK).unwrap().is_none());

    let slot = rig.reach_next_slot(DAILY).unwrap();
    let done = rig
        .wait_for_done(QUEUE, BOOK, slot, Duration::from_secs(30))
        .unwrap();
    assert_eq!(
        done.key.as_deref(),
        Some(format!("schedule:{DAILY}:{slot}").as_str())
    );
    assert_eq!(done.attempts, 1);
    assert_eq!(mine.last_done(QUEUE, BOOK).unwrap().unwrap().id, done.id);
    assert_eq!(mine.history(&done.id).unwrap().len(), 1);
    // The schedule moved on to the next morning.
    let next = mine
        .schedules()
        .unwrap()
        .into_iter()
        .find(|s| s.id == DAILY)
        .unwrap()
        .next_slot_ms;
    assert!(next > slot, "the next slot is after the one that fired");
    assert_eq!(mine.fires(DAILY, 10).unwrap().len(), 1);
    rig.stop();

    // The visit the handler booked, through the module's own command.
    assert_eq!(tally(&app, "memory"), before + 1);
    let found = testkit::call(&app, "site_visit.list", Value::Map(Default::default())).unwrap();
    assert!(
        format!("{found:?}").contains(&done.id),
        "the visit names the job that booked it: {found:?}"
    );
    assert!(format!("{found:?}").contains(INSPECTION_SITE));
}

/// A module's handle reaches its own queue and no other.
#[test]
fn the_module_enqueues_only_into_its_own_queue() {
    let app = obop::app::App::in_memory(&build()).unwrap();
    let rig = testkit::start_jobs(&app).unwrap();
    let mine = rig.module(ID);
    let job = obop_native::NewJob::new(QUEUE, BOOK, Default::default()).key("by-hand-1");
    let since = rig.now_ms();
    let id = mine.enqueue(job).unwrap().id;
    let done = rig
        .wait_for_done(QUEUE, BOOK, since, Duration::from_secs(30))
        .unwrap();
    assert_eq!(done.id, id);
    let foreign = obop_native::NewJob::new("mail", BOOK, Default::default()).key("x");
    assert!(mine.enqueue(foreign).is_err());
    rig.stop();
}

fn visit(app: &obop::app::App, site: &str) {
    testkit::call(
        app,
        "site_visit.create",
        Value::map([("site", Value::text(site))]),
    )
    .unwrap();
}

/// D100 Decision 13, end to end: the evening schedule's job acts as the local account
/// `visits-loader`, made with `visits.loader` and `visits.reader` only,
/// and writes the read-only model `visit_count` with `bulk_upsert`; the administrator, who holds
/// the write group only by being one, cannot write it, and the security log names the account
/// and the job.
#[test]
fn the_evening_schedule_publishes_the_counts_as_the_loader_account() {
    let app = obop::app::App::in_memory(&build()).unwrap();
    // The account, with the two groups it needs and nothing else. (An administrator makes it with
    // `user_account.add`, which is not bound without an identity provider; the kit makes the same
    // local account directly.)
    testkit::add_account(&app, ACCOUNT, &[LOADER, READER]).unwrap();
    visit(&app, "Harbour road 4");
    visit(&app, "Harbour road 4");
    visit(&app, "Main street 1");
    // Read-only: an administrator does not write it by being one (D103). (The kit's own `admin`
    // holds every group by name, the write group too, so it is not the one asked here.)
    let administrator = Principal::user("an-administrator", &[obop_commands::ADMIN_GROUP]);
    let by_hand = testkit::call_as(
        &app,
        &administrator,
        &format!("{COUNTS}.create"),
        Value::map([("site", Value::text("x"))]),
    );
    assert!(by_hand.is_err(), "{by_hand:?}");

    let rig = testkit::start_jobs(&app).unwrap();
    let slot = rig.reach_next_slot(NIGHTLY).unwrap();
    let done = rig
        .wait_for_done(COUNTS_QUEUE, PUBLISH, slot, Duration::from_secs(30))
        .unwrap();
    assert_eq!(
        done.key.as_deref(),
        Some(format!("schedule:{NIGHTLY}:{slot}").as_str())
    );
    rig.stop();

    let counts = testkit::call(
        &app,
        &format!("{COUNTS}.list"),
        Value::Map(Default::default()),
    )
    .unwrap();
    let Value::List(rows) = counts else {
        panic!("list answered {counts:?}")
    };
    let mut seen: Vec<(String, i64)> = rows
        .iter()
        .filter_map(|r| match r {
            Value::Map(m) => match (m.get("site"), m.get("visits")) {
                (Some(Value::Text(s)), Some(Value::Int(n))) => Some((s.clone(), *n)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    // The morning schedule may fire too while the clock moves to the evening; its visit is not
    // one of the test's.
    seen.retain(|(site, _)| site != INSPECTION_SITE);
    seen.sort();
    assert_eq!(
        seen,
        [
            ("Harbour road 4".to_string(), 2),
            ("Main street 1".to_string(), 1)
        ]
    );
    let log = testkit::call(&app, "security_event.list", Value::Map(Default::default())).unwrap();
    let log = format!("{log:?}");
    assert!(
        log.contains("job_ran_as") && log.contains(&format!("job:{}", done.id)),
        "{log}"
    );
}
