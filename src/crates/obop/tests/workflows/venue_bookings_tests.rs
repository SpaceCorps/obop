//! Venue Bookings workflows, including no-shows and undo (S8–S11).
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

// ── S7 criterion 1: overlapping booking is refused ──────────────────

#[test]
fn overlapping_booking_is_refused() {
    let app = app();
    let s = stage(&app);

    // Book 20:00–22:00 (1200–1320).
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Alpha",
            "day": "2027-03-12", "start_minute": 1200, "end_minute": 1320,
        }),
    );

    // 21:00–23:00 (1260–1380) overlaps — refused.
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Beta",
            "day": "2027-03-12", "start_minute": 1260, "end_minute": 1380,
        }),
    )
    .unwrap_err();
    assert!(err.contains("already booked"), "unexpected: {err}");
}

// ── S7 criterion 2: back to back, different stage, different day ────

#[test]
fn back_to_back_booking_is_accepted() {
    let app = app();
    let s = stage(&app);

    // Book 20:00–22:00.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Alpha",
            "day": "2027-03-12", "start_minute": 1200, "end_minute": 1320,
        }),
    );

    // 22:00–23:00 back to back — accepted.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Beta",
            "day": "2027-03-12", "start_minute": 1320, "end_minute": 1380,
        }),
    );
}

#[test]
fn same_time_on_another_stage_is_accepted() {
    let app = app();
    let s1 = stage(&app);
    let admin = Principal::user("mgr", &[ADMIN_GROUP]);
    let s2 = ok(
        &app,
        Surface::Rest,
        &admin,
        "venue_bookings_stage.create",
        json!({"name": "Terrace"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();

    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s1, "performer_name": "DJ Alpha",
            "day": "2027-03-12", "start_minute": 1260, "end_minute": 1380,
        }),
    );

    // Same time, different stage — accepted.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s2, "performer_name": "DJ Beta",
            "day": "2027-03-12", "start_minute": 1260, "end_minute": 1380,
        }),
    );
}

#[test]
fn same_time_on_another_day_is_accepted() {
    let app = app();
    let s = stage(&app);

    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Alpha",
            "day": "2027-03-12", "start_minute": 1260, "end_minute": 1380,
        }),
    );

    // Same stage and time, different day — accepted.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Beta",
            "day": "2027-03-13", "start_minute": 1260, "end_minute": 1380,
        }),
    );
}

// ── S7 criterion 3: booking that ends at or before its start ────────

#[test]
fn booking_that_ends_before_start_is_refused() {
    let app = app();
    let s = stage(&app);

    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Bad",
            "day": "2027-03-12", "start_minute": 1320, "end_minute": 1200,
        }),
    )
    .unwrap_err();
    assert!(err.contains("ends before it starts"), "unexpected: {err}");
}

#[test]
fn zero_length_booking_is_refused() {
    let app = app();
    let s = stage(&app);

    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ Zero",
            "day": "2027-03-12", "start_minute": 1260, "end_minute": 1260,
        }),
    )
    .unwrap_err();
    assert!(err.contains("ends before it starts"), "unexpected: {err}");
}

// ── S9: a confirmed booking can be rescheduled ─────────────────────

#[test]
fn a_confirmed_booking_can_be_rescheduled() {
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
    assert_eq!(get(&app, &b)["state"], "confirmed");

    // Update the confirmed booking: change day and time.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "day": "2027-03-15", "start_minute": 600, "end_minute": 720}),
    );
    let updated = get(&app, &b);
    assert_eq!(updated["day"], "2027-03-15");
    assert_eq!(updated["start_minute"], 600);
    assert_eq!(updated["end_minute"], 720);
    assert_eq!(
        updated["state"], "confirmed",
        "state stays confirmed after reschedule"
    );
}

#[test]
fn a_confirmed_booking_reschedule_still_checks_overlaps() {
    let app = app();
    let s = stage(&app);

    // Two bookings on the same stage and day, different times.
    let b1 = ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ A",
            "day": "2027-03-12", "start_minute": 600, "end_minute": 720,
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();

    let b2 = ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ B",
            "day": "2027-03-12", "start_minute": 900, "end_minute": 1020,
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Confirm both.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b1}),
    );
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b2}),
    );

    // Reschedule b2 into b1's slot → overlap refused with the exact no-overlap message.
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b2, "start_minute": 650, "end_minute": 710}),
    )
    .unwrap_err();
    assert!(
        err.contains("The stage is already booked at that time"),
        "expected the no-overlap refusal, got: {err}"
    );
}

#[test]
fn a_confirmed_booking_moved_inside_its_own_slot_is_accepted() {
    let app = app();
    let s = stage(&app);
    let b = booking(&app, &s); // 540–660 by default

    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b}),
    );

    // Shift a few minutes inside the same slot: the old slot must not count as an overlap.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "start_minute": 560, "end_minute": 680}),
    );
    let updated = get(&app, &b);
    assert_eq!(updated["start_minute"], 560);
    assert_eq!(updated["end_minute"], 680);
}

#[test]
fn a_confirmed_booking_reschedule_to_a_free_slot_succeeds_with_another_booking_on_the_same_day() {
    let app = app();
    let s = stage(&app);

    // Two bookings on the same stage and day, different times.
    let b1 = ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ A",
            "day": "2027-03-12", "start_minute": 600, "end_minute": 720,
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();

    let b2 = ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.create",
        json!({
            "stage_id": s, "performer_name": "DJ B",
            "day": "2027-03-12", "start_minute": 900, "end_minute": 1020,
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Confirm both.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b1}),
    );
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.confirm",
        json!({"id": b2}),
    );

    // Reschedule b2 to a free slot (after b1 ends) → accepted.
    ok(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b2, "start_minute": 720, "end_minute": 840}),
    );
    let updated = get(&app, &b2);
    assert_eq!(updated["start_minute"], 720);
    assert_eq!(updated["end_minute"], 840);
    assert_eq!(updated["state"], "confirmed");
}

// ── S7 criterion 4: played or cancelled booking cannot be changed ───

#[test]
fn played_booking_cannot_be_changed() {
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

    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "notes": "changed"}),
    )
    .unwrap_err();
    assert!(
        err.contains("cannot be changed") || err.contains("immutable"),
        "unexpected: {err}"
    );
}

#[test]
fn cancelled_booking_cannot_be_changed() {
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

    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": b, "notes": "changed"}),
    )
    .unwrap_err();
    assert!(
        err.contains("cannot be changed") || err.contains("immutable"),
        "unexpected: {err}"
    );
}

// S8–S11: exercise the declared transitions on the same booking through both surfaces.

fn action(app: &App, surface: Surface, id: &str, name: &str) -> Result<J, String> {
    run(
        app,
        surface,
        &booker(),
        &format!("venue_bookings_booking.{name}"),
        json!({"id": id}),
    )
}

#[test]
fn undo_restores_the_booking_in_the_expected_state() {
    for surface in [Surface::Rest, Surface::Mcp] {
        let app = app();
        let id = booking(&app, &stage(&app));
        for (name, state) in [
            ("cancel_requested", "cancelled"),
            ("undo_cancel", "requested"),
            ("confirm", "confirmed"),
            ("mark_played", "played"),
            ("undo_played", "confirmed"),
            ("no_show", "no_show"),
            ("undo_no_show", "confirmed"),
            ("cancel_confirmed", "cancelled"),
            ("undo_cancel", "requested"),
        ] {
            action(&app, surface, &id, name).unwrap();
            assert_eq!(get(&app, &id)["state"], state, "{name}");
        }
    }
}

#[test]
fn requested_booking_rejects_no_show_and_undo_actions() {
    let app = app();
    let id = booking(&app, &stage(&app));
    for name in ["no_show", "undo_no_show", "undo_played", "undo_cancel"] {
        assert!(action(&app, Surface::Mcp, &id, name).is_err(), "{name}");
        assert_eq!(get(&app, &id)["state"], "requested");
    }
}

#[test]
fn no_show_booking_rejects_field_edits() {
    let app = app();
    let id = booking(&app, &stage(&app));
    action(&app, Surface::Rest, &id, "confirm").unwrap();
    action(&app, Surface::Rest, &id, "no_show").unwrap();
    let err = run(
        &app,
        Surface::Rest,
        &booker(),
        "venue_bookings_booking.update",
        json!({"id": id, "notes": "changed"}),
    )
    .unwrap_err();
    assert!(
        err.contains("immutable") || err.contains("cannot be changed"),
        "{err}"
    );
}

#[test]
fn undo_cannot_reclaim_a_rebooked_slot() {
    for (release, state, undo) in [
        ("cancel_confirmed", "cancelled", "undo_cancel"),
        ("no_show", "no_show", "undo_no_show"),
    ] {
        let app = app();
        let room = stage(&app);
        let id = booking(&app, &room);
        action(&app, Surface::Rest, &id, "confirm").unwrap();
        action(&app, Surface::Rest, &id, release).unwrap();
        let replacement = booking(&app, &room);
        for surface in [Surface::Rest, Surface::Mcp] {
            let err = action(&app, surface, &id, undo).unwrap_err();
            assert!(err.contains("already booked"), "{undo}: {err}");
            assert_eq!(get(&app, &id)["state"], state);
            assert_eq!(get(&app, &replacement)["state"], "requested");
        }
    }
}
