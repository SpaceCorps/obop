//! The tests of the module itself, over every store the testkit starts: the commands work, the
//! module is on every surface, and its source names no table of obop.

use example_visits::{ID, Visits};
use obop::Build;
use obop::testkit::{self, assert_surface_parity, check_all_modules};
use obop_commands::Value;
use std::path::Path;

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
