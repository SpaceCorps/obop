//! What a customer's build checks about itself, from the build the binary runs: every command of
//! its modules is on every surface, every route binds such a command, and the install gate over
//! every module passes. The same three lines belong in the test suite of any customer build.

use obop::app::App;
use obop::testkit::{
    self, RouteBinding, assert_route_parity, assert_surface_parity, check_all_modules,
};

#[test]
fn every_command_is_on_every_surface() {
    let app = App::in_memory(&example_obop::build()).unwrap();
    assert_surface_parity(&app);
}

/// The module has no routes yet. A module that has them lists what each binds, and the kit checks
/// that the command is on all surfaces. (obop has no module routes in this version, so the list
/// is the module's own.)
#[test]
fn every_route_binds_a_command_that_is_on_every_surface() {
    let app = App::in_memory(&example_obop::build()).unwrap();
    assert_route_parity(
        &app,
        &[
            RouteBinding::new("GET /visits", "site_visit.list"),
            RouteBinding::new("GET /visits/tally", "site_visit.tally"),
        ],
    );
}

#[test]
fn the_install_gate_passes_for_every_module_of_the_build() {
    let app = App::in_memory(&example_obop::build()).unwrap();
    check_all_modules(&app).assert_passes();
}

#[test]
fn the_demo_data_of_the_module_is_seeded_with_the_rest() {
    let app = App::in_memory(&example_obop::build()).unwrap();
    app.seed_demo();
    assert_eq!(app.store.count("site_visit"), 1);
    let _ = testkit::admin(&app);
}
