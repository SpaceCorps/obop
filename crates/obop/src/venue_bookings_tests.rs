//! Venue Bookings S4: Confirm a booking.
//!
//! Acceptance criteria (from `docs/spec/venue-bookings.md`, S4):
//! - Given a *requested* booking, when I confirm it, then it is *confirmed*.
//! - Given a booking that is not *requested*, then it cannot be confirmed.
//! - The status cannot be changed by editing the field or by dragging a card:
//!   only through the declared actions.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

const BOOKER_GROUP: &str = "venue_bookings.booker";
const MANAGER_GROUP: &str = "venue_bookings.manager";

fn app() -> App {
    let app = App::new();
    app.installer
        .install(
            &Bundled.fetch("venue_bookings").unwrap(),
            "marketplace",
            "test",
        )
        .unwrap();
    app
}

fn booker() -> Principal {
    Principal::user("booker", &[BOOKER_GROUP, MANAGER_GROUP])
}

fn run(app: &App, surface: Surface, p: &Principal, cmd: &str, input: J) -> Result<J, String> {
    match app.dispatcher.call(
        surface,
        p,
        &mut Vault::new(),
        cmd,
        &Value::from_json(&input),
    ) {
        Ok(r) => Ok(r.value.to_json()),
        Err(CallError::Handler(m)) => Err(m),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn ok(app: &App, surface: Surface, p: &Principal, cmd: &str, input: J) -> J {
    run(app, surface, p, cmd, input).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn stage(app: &App) -> String {
    let admin = Principal::user("mgr", &[ADMIN_GROUP]);
    ok(
        app,
        Surface::Rest,
        &admin,
        "venue_bookings_stage.create",
        json!({"name": "Main room"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn booking(app: &App, stage_id: &str) -> String {
    ok(
        app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": stage_id,
            "performer_name": "DJ PiPi",
            "day": "2027-03-12",
            "start_minute": 1260,
            "end_minute": 1380,
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn get(app: &App, id: &str) -> J {
    ok(
        app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.get",
        json!({"id": id}),
    )
}

// ── S4 criterion 1: confirm a requested booking ─────────────────────

#[test]
fn confirm_a_requested_booking() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // Starts as requested.
    assert_eq!(get(&app, &b)["state"], "requested");

    // Confirm through REST.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "confirmed");
}

#[test]
fn confirm_a_requested_booking_over_mcp() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    ok(
        &app,
        Surface::Mcp,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "confirmed");
}

// ── S4 criterion 2: cannot confirm a non-requested booking ──────────

#[test]
fn cannot_confirm_a_confirmed_booking() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // Move to confirmed.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );

    // Trying again must fail.
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    )
    .unwrap_err();
    assert!(
        err.contains("confirm") || err.contains("requested"),
        "unexpected refusal: {err}"
    );
}

#[test]
fn cannot_confirm_a_cancelled_booking() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // Cancel the requested booking.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.cancel_requested",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "cancelled");

    // Confirm must fail.
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    )
    .unwrap_err();
    assert!(
        err.contains("confirm") || err.contains("requested"),
        "unexpected refusal: {err}"
    );
}

#[test]
fn cannot_confirm_a_played_booking() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // requested → confirmed → played.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.mark_played",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "played");

    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    )
    .unwrap_err();
    assert!(
        err.contains("confirm") || err.contains("requested"),
        "unexpected refusal: {err}"
    );
}

// ── S4 criterion 3: status only moves along declared actions ────────

#[test]
fn update_with_a_valid_transition_runs_the_action() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // D48: sending state = "confirmed" through update finds the confirm action
    // and runs it implicitly. The status moves, and the action's checks apply.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "state": "confirmed"}),
    );
    assert_eq!(get(&app, &b)["state"], "confirmed");
}

#[test]
fn update_with_an_undeclared_transition_is_refused() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // requested → played has no declared action, so the update must be refused.
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "state": "played"}),
    )
    .unwrap_err();
    assert!(
        err.contains("state") || err.contains("played") || err.contains("action"),
        "unexpected refusal: {err}"
    );
    assert_eq!(get(&app, &b)["state"], "requested");
}

#[test]
fn update_with_an_undeclared_transition_is_refused_over_mcp() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    let err = run(
        &app,
        Surface::Mcp,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "state": "played"}),
    )
    .unwrap_err();
    assert!(
        err.contains("state") || err.contains("played") || err.contains("action"),
        "unexpected refusal: {err}"
    );
    assert_eq!(get(&app, &b)["state"], "requested");
}

// ── S5 criterion 1: mark a confirmed booking as played ──────────────

#[test]
fn mark_a_confirmed_booking_as_played() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // requested → confirmed.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );

    // confirmed → played.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.mark_played",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "played");
}

// ── S5 criterion 2: cannot mark a non-confirmed booking as played ───

#[test]
fn cannot_mark_a_requested_booking_as_played() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // Still requested — mark_played must fail.
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.mark_played",
        json!({"id": b}),
    )
    .unwrap_err();
    assert!(
        err.contains("mark_played") || err.contains("confirmed"),
        "unexpected refusal: {err}"
    );
    assert_eq!(get(&app, &b)["state"], "requested");
}

#[test]
fn cannot_mark_a_cancelled_booking_as_played() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // requested → cancelled.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.cancel_requested",
        json!({"id": b}),
    );

    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.mark_played",
        json!({"id": b}),
    )
    .unwrap_err();
    assert!(
        err.contains("mark_played") || err.contains("confirmed"),
        "unexpected refusal: {err}"
    );
    assert_eq!(get(&app, &b)["state"], "cancelled");
}

// ── S6 criterion 1: cancel a requested booking ─────────────────────

#[test]
fn cancel_a_requested_booking() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.cancel_requested",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "cancelled");
}

// ── S6 criterion 2: cancel a confirmed booking ─────────────────────

#[test]
fn cancel_a_confirmed_booking() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.cancel_confirmed",
        json!({"id": b}),
    );
    assert_eq!(get(&app, &b)["state"], "cancelled");
}

// ── S6 criterion 3: a cancelled booking frees the slot ──────────────

#[test]
fn a_cancelled_booking_frees_the_slot() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s);

    // Cancel it.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.cancel_requested",
        json!({"id": b}),
    );

    // Book the same stage, day and time — should succeed.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s,
            "performer_name": "DJ Remix",
            "day": "2027-03-12",
            "start_minute": 1260,
            "end_minute": 1380,
        }),
    );
}
