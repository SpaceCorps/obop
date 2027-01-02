//! Events E1–E8: module tests for the events package.
//!
//! Each test maps to an acceptance criterion in `docs/spec/events.md`.

use crate::app::App;
use obop_commands::{CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use serde_json::{Value as J, json};

const MANAGER_GROUP: &str = "events.manager";
const DOOR_GROUP: &str = "events.door";

fn app() -> App {
    let app = App::new();
    app.installer
        .install(&Bundled.fetch("events").unwrap(), "marketplace", "test")
        .unwrap();
    app
}

fn manager() -> Principal {
    Principal::user("mgr", &[MANAGER_GROUP, DOOR_GROUP])
}

fn door() -> Principal {
    Principal::user("door", &[DOOR_GROUP])
}

fn agent() -> Principal {
    Principal::agent(
        "bot",
        &[MANAGER_GROUP, DOOR_GROUP],
        &[MANAGER_GROUP, DOOR_GROUP],
    )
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

fn category(app: &App) -> String {
    ok(
        app,
        Surface::Rest,
        &manager(),
        "events_category.create",
        json!({"name": "Lecture"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn space(app: &App) -> String {
    ok(
        app,
        Surface::Rest,
        &manager(),
        "events_space.create",
        json!({"name": "Hall A"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// An event that has taken place, so that it can also be marked done.
fn event(app: &App, cat: &str) -> String {
    ok(
        app,
        Surface::Rest,
        &manager(),
        "events_event.create",
        json!({
            "name": "Rust for beginners",
            "members":"door",
            "category_id": cat,
            "starts_at": "2025-01-14T18:00:00Z",
            "ends_at": "2025-01-14T20:00:00Z",
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn get_event(app: &App, id: &str) -> J {
    ok(
        app,
        Surface::Rest,
        &manager(),
        "events_event.get",
        json!({"id": id}),
    )
}

fn attendee(app: &App, event_id: &str, name: &str, party_size: i64) -> String {
    ok(
        app,
        Surface::Rest,
        &manager(),
        "events_attendee.create",
        json!({
            "event_id": event_id,
            "name": name,
            "party_size": party_size,
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string()
}

// ── E1. Manage categories ───────────────────────────────────────────────────

#[test]
fn e1_add_a_category() {
    let app = app();
    let r = ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_category.create",
        json!({"name": "Lecture"}),
    );
    assert_eq!(r["active"], true);
    let list = ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_category.list",
        json!({}),
    );
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "Lecture")
    );
}

#[test]
fn e1_category_without_name_is_refused() {
    let app = app();
    let e = run(
        &app,
        Surface::Mcp,
        &manager(),
        "events_category.create",
        json!({}),
    );
    assert!(e.is_err(), "expected refusal for missing name");
}

#[test]
fn e1_inactive_category_kept_on_existing_events() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    // Deactivate
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_category.update",
        json!({"id": cat, "active": false}),
    );
    // Event still has it
    let r = get_event(&app, &ev);
    assert_eq!(r["category_id"], cat);
}

#[test]
fn e1_door_can_see_categories_but_not_add() {
    let app = app();
    category(&app);
    // Can list
    let list = ok(
        &app,
        Surface::Rest,
        &door(),
        "events_category.list",
        json!({}),
    );
    assert!(!list.as_array().unwrap().is_empty());
    // Cannot create
    let e = run(
        &app,
        Surface::Rest,
        &door(),
        "events_category.create",
        json!({"name": "Concert"}),
    );
    assert!(e.is_err());
}

// ── E2. Manage spaces ───────────────────────────────────────────────────────

#[test]
fn e2_add_a_space() {
    let app = app();
    let r = ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_space.create",
        json!({"name": "Hall A"}),
    );
    assert_eq!(r["active"], true);
}

#[test]
fn e2_space_without_name_is_refused() {
    let app = app();
    let e = run(
        &app,
        Surface::Mcp,
        &manager(),
        "events_space.create",
        json!({}),
    );
    assert!(e.is_err());
}

// ── E3. Create an event ─────────────────────────────────────────────────────

#[test]
fn e3_create_event_starts_as_draft() {
    let app = app();
    let cat = category(&app);
    let r = ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_event.create",
        json!({
            "name": "Rust for beginners",
            "category_id": cat,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T20:00:00Z",
        }),
    );
    assert_eq!(r["state"], "draft");
}

#[test]
fn e3_event_ends_before_start_is_refused() {
    let app = app();
    let cat = category(&app);
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.create",
        json!({
            "name": "Bad event",
            "category_id": cat,
            "starts_at": "2027-01-14T20:00:00Z",
            "ends_at": "2027-01-14T18:00:00Z",
        }),
    );
    assert!(e.is_err());
}

#[test]
fn e3_event_crossing_midnight_is_accepted() {
    let app = app();
    let cat = category(&app);
    let r = ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.create",
        json!({
            "name": "Night event",
            "category_id": cat,
            "starts_at": "2027-01-14T23:00:00Z",
            "ends_at": "2027-01-15T05:00:00Z",
        }),
    );
    assert_eq!(r["state"], "draft");
}

#[test]
fn e3_multiday_event_is_accepted() {
    let app = app();
    let cat = category(&app);
    let r = ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.create",
        json!({
            "name": "Conference",
            "category_id": cat,
            "starts_at": "2027-05-09T09:00:00Z",
            "ends_at": "2027-05-10T17:00:00Z",
        }),
    );
    assert_eq!(r["state"], "draft");
}

#[test]
fn e3_missing_name_or_category_is_refused() {
    let app = app();
    let cat = category(&app);
    // No name
    let e = run(
        &app,
        Surface::Mcp,
        &manager(),
        "events_event.create",
        json!({
            "category_id": cat,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T20:00:00Z",
        }),
    );
    assert!(e.is_err());
    // No category
    let e = run(
        &app,
        Surface::Mcp,
        &manager(),
        "events_event.create",
        json!({
            "name": "No category",
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T20:00:00Z",
        }),
    );
    assert!(e.is_err());
}

// ── E4. Announce, finish or cancel an event ─────────────────────────────────

#[test]
fn e4_announce_a_draft_event() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["state"], "announced");
}

#[test]
fn e4_mark_announced_event_as_done() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.mark_done",
        json!({"id": ev}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["state"], "done");
}

#[test]
fn e4_an_event_is_not_marked_done_before_it_starts() {
    let app = app();
    let cat = category(&app);
    let ev = ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.create",
        json!({
            "name": "Still to come",
            "category_id": cat,
            "starts_at": "2999-01-14T18:00:00Z",
            "ends_at": "2999-01-14T20:00:00Z",
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    for surface in [Surface::Rest, Surface::Mcp] {
        let e = run(
            &app,
            surface,
            &manager(),
            "events_event.mark_done",
            json!({"id": ev}),
        )
        .unwrap_err();
        assert!(e.contains("The event has not started yet"), "{e}");
    }
    assert_eq!(get_event(&app, &ev)["state"], "announced");
}

#[test]
fn e4_cancel_a_draft_event() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.cancel_draft",
        json!({"id": ev}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["state"], "cancelled");
}

#[test]
fn e4_cancel_an_announced_event() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.cancel_announced",
        json!({"id": ev}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["state"], "cancelled");
}

#[test]
fn e4_done_event_cannot_be_changed() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.mark_done",
        json!({"id": ev}),
    );
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.update",
        json!({"id": ev, "name": "Changed"}),
    );
    assert!(e.is_err());
}

#[test]
fn e4_cancelled_event_cannot_be_changed() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.cancel_draft",
        json!({"id": ev}),
    );
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.update",
        json!({"id": ev, "name": "Changed"}),
    );
    assert!(e.is_err());
}

#[test]
fn e4_done_event_freezes_programme_items() {
    let app = app();
    let cat = category(&app);
    let sp = space(&app);
    let ev = event(&app, &cat);
    let item = ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk",
            "presenter_name": "Anna",
            "space_id": sp,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T18:45:00Z",
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.mark_done",
        json!({"id": ev}),
    );
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.update",
        json!({"id": item, "title": "Changed"}),
    );
    assert!(
        e.is_err(),
        "programme item on a done event should be frozen"
    );
}

#[test]
fn e4_done_event_freezes_attendees() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att = attendee(&app, &ev, "Lisa", 1);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.announce",
        json!({"id": ev}),
    );
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_event.mark_done",
        json!({"id": ev}),
    );
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_attendee.update",
        json!({"id": att, "name": "Changed"}),
    );
    assert!(e.is_err(), "attendee on a done event should be frozen");
}

// ── The record of an event ──────────────────────────────────────────────────

#[test]
fn an_event_holds_its_programme_and_its_attendee_list() {
    let app = app();
    let meta = app.dispatcher.meta(Surface::Rest, &manager());
    let event = meta
        .iter()
        .flat_map(|m| &m.models)
        .find(|m| m.name == "events_event")
        .expect("events_event in meta");
    let children: Vec<(&str, &str, Option<&str>)> = event
        .children
        .iter()
        .map(|c| (c.model.as_str(), c.via.as_str(), c.shape.as_deref()))
        .collect();
    assert_eq!(
        children,
        [
            ("events_programme_item", "event_id", Some("list")),
            ("events_attendee", "event_id", Some("list")),
        ]
    );
}

#[test]
fn the_attendee_list_opens_on_the_expected_guests() {
    let app = app();
    let meta = app.dispatcher.meta(Surface::Rest, &door());
    let ui = meta
        .iter()
        .flat_map(|m| &m.models)
        .find(|m| m.name == "events_attendee")
        .and_then(|m| m.ui.clone())
        .expect("events_attendee has ui");
    assert_eq!(ui.default_filter.as_deref(), Some("Expected"));
    let filter = ui.filters.iter().find(|f| f.label == "Expected");
    assert_eq!(
        filter.map(|f| f.filter.source.as_str()),
        Some("state = expected")
    );
}

// ── E5. Build the programme ─────────────────────────────────────────────────

#[test]
fn e5_add_programme_item() {
    let app = app();
    let cat = category(&app);
    let sp = space(&app);
    let ev = event(&app, &cat);
    let r = ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Why Rust",
            "presenter_name": "Anna Berg",
            "space_id": sp,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T18:45:00Z",
        }),
    );
    assert_eq!(r["title"], "Why Rust");
}

#[test]
fn e5_overlapping_items_in_one_space_are_refused() {
    let app = app();
    let cat = category(&app);
    let sp = space(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk 1",
            "presenter_name": "A",
            "space_id": sp,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T18:45:00Z",
        }),
    );
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk 2",
            "presenter_name": "B",
            "space_id": sp,
            "starts_at": "2027-01-14T18:30:00Z",
            "ends_at": "2027-01-14T19:00:00Z",
        }),
    );
    assert!(e.is_err());
}

#[test]
fn e5_back_to_back_items_accepted() {
    let app = app();
    let cat = category(&app);
    let sp = space(&app);
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk 1",
            "presenter_name": "A",
            "space_id": sp,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T18:45:00Z",
        }),
    );
    // Back to back: starts at 18:45
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk 2",
            "presenter_name": "B",
            "space_id": sp,
            "starts_at": "2027-01-14T18:45:00Z",
            "ends_at": "2027-01-14T19:30:00Z",
        }),
    );
}

#[test]
fn e5_same_time_in_another_space_accepted() {
    let app = app();
    let cat = category(&app);
    let sp1 = space(&app);
    let sp2 = ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_space.create",
        json!({"name": "Room B"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ev = event(&app, &cat);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk 1",
            "presenter_name": "A",
            "space_id": sp1,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T18:45:00Z",
        }),
    );
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Talk 2",
            "presenter_name": "B",
            "space_id": sp2,
            "starts_at": "2027-01-14T18:00:00Z",
            "ends_at": "2027-01-14T18:45:00Z",
        }),
    );
}

#[test]
fn e5_item_ends_before_start_is_refused() {
    let app = app();
    let cat = category(&app);
    let sp = space(&app);
    let ev = event(&app, &cat);
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_programme_item.create",
        json!({
            "event_id": ev,
            "title": "Bad item",
            "presenter_name": "X",
            "space_id": sp,
            "starts_at": "2027-01-14T19:00:00Z",
            "ends_at": "2027-01-14T18:00:00Z",
        }),
    );
    assert!(e.is_err());
}

// ── E6. Keep the attendee list ──────────────────────────────────────────────

#[test]
fn e6_add_attendee_with_party_size() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att = ok(
        &app,
        Surface::Mcp,
        &manager(),
        "events_attendee.create",
        json!({
            "event_id": ev,
            "name": "Lisa Ek",
            "party_size": 3,
        }),
    );
    assert_eq!(att["state"], "expected");
    assert_eq!(att["party_size"], 3);
    // Check event computed fields
    let r = get_event(&app, &ev);
    assert_eq!(r["expected_people"], 3);
}

#[test]
fn e6_party_size_zero_is_refused() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let e = run(
        &app,
        Surface::Rest,
        &manager(),
        "events_attendee.create",
        json!({
            "event_id": ev,
            "name": "Bad",
            "party_size": 0,
        }),
    );
    assert!(e.is_err());
}

#[test]
fn e6_cancel_attendee_does_not_count_as_expected() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att = attendee(&app, &ev, "Lisa", 3);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_attendee.cancel",
        json!({"id": att}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["expected_people"], 0);
}

#[test]
fn e6_attendee_name_is_masked_for_agents() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att_id = attendee(&app, &ev, "Lisa Ek", 1);
    // Agent sees masked name
    let r = ok(
        &app,
        Surface::Mcp,
        &agent(),
        "events_attendee.get",
        json!({"id": att_id}),
    );
    assert_ne!(r["name"], "Lisa Ek", "name should be masked for agents");
}

// ── E7. Check in at the door ────────────────────────────────────────────────

#[test]
fn e7_check_in_expected_attendee() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att = attendee(&app, &ev, "Lisa", 3);
    ok(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.check_in",
        json!({"id": att}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["arrived_people"], 3);
}

#[test]
fn e7_check_in_already_checked_in_is_refused() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att = attendee(&app, &ev, "Lisa", 1);
    ok(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.check_in",
        json!({"id": att}),
    );
    let e = run(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.check_in",
        json!({"id": att}),
    );
    assert!(e.is_err());
}

#[test]
fn e7_check_in_cancelled_attendee_is_refused() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    let att = attendee(&app, &ev, "Lisa", 1);
    ok(
        &app,
        Surface::Rest,
        &manager(),
        "events_attendee.cancel",
        json!({"id": att}),
    );
    let e = run(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.check_in",
        json!({"id": att}),
    );
    assert!(e.is_err());
}

#[test]
fn e7_door_cannot_add_or_cancel_attendees() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    // Cannot create
    let e = run(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.create",
        json!({"event_id": ev, "name": "X", "party_size": 1}),
    );
    assert!(e.is_err());
    // Cannot cancel
    let att = attendee(&app, &ev, "Lisa", 1);
    let e = run(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.cancel",
        json!({"id": att}),
    );
    assert!(e.is_err());
}

// ── E8. See arrivals ────────────────────────────────────────────────────────

#[test]
fn e8_expected_and_arrived_on_the_event() {
    let app = app();
    let cat = category(&app);
    let ev = event(&app, &cat);
    attendee(&app, &ev, "Lisa", 3);
    let att2 = attendee(&app, &ev, "Erik", 2);
    ok(
        &app,
        Surface::Rest,
        &door(),
        "events_attendee.check_in",
        json!({"id": att2}),
    );
    let r = get_event(&app, &ev);
    assert_eq!(r["expected_people"], 5);
    assert_eq!(r["arrived_people"], 2);
}
