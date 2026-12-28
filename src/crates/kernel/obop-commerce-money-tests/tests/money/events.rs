//! A cancelled event gives its halls back.

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_pkg::{Bundled, Installer, Marketplace};
use serde_json::{Value as J, json};
use std::sync::Arc;

struct Events {
    d: Arc<Dispatcher>,
    inst: Arc<Installer>,
    category: String,
    hall: String,
}

impl Events {
    fn of(package: &str, source: &str) -> Events {
        let store = Store::new();
        let d = Arc::new(Dispatcher::new());
        base::register(&d, &store);
        product::register(&d, &store);
        let inst = Installer::new(
            store,
            &d,
            vec![base::module(), product::module()],
            Arc::new(Bundled),
        );
        inst.install(package, source, "test")
            .unwrap_or_else(|e| panic!("events: {e}"));
        let mut e = Events {
            d,
            inst,
            category: String::new(),
            hall: String::new(),
        };
        e.category = e.make("events_category", json!({"name": "Lecture"}));
        e.hall = e.make("events_space", json!({"name": "Hall A"}));
        e
    }

    fn call(&self, cmd: &str, input: J) -> Result<J, String> {
        let manager = Principal::user("mgr", &["events.manager", "events.door"]);
        match self.d.call(
            Surface::Rest,
            &manager,
            &mut Vault::new(),
            cmd,
            &Value::from_json(&input),
        ) {
            Ok(r) => Ok(r.value.to_json()),
            Err(CallError::Handler(m)) => Err(m),
            Err(e) => Err(format!("{e:?}")),
        }
    }

    fn make(&self, model: &str, input: J) -> String {
        let made = self
            .call(&format!("{model}.create"), input)
            .unwrap_or_else(|e| panic!("{model}: {e}"));
        made["id"].as_str().unwrap().to_string()
    }

    /// In the past: an event is marked done only after it has started.
    fn event(&self, name: &str) -> String {
        self.make(
            "events_event",
            json!({"name": name, "category_id": self.category,
                   "starts_at": "2025-01-14T18:00:00Z", "ends_at": "2025-01-14T22:00:00Z"}),
        )
    }

    /// A programme item of `event` in the hall, for 45 minutes from `hour`.
    fn book(&self, event: &str, hour: u32) -> Result<J, String> {
        self.call(
            "events_programme_item.create",
            json!({"event_id": event, "title": "Talk", "presenter_name": "Anna",
                   "space_id": self.hall,
                   "starts_at": format!("2025-01-14T{hour}:00:00Z"),
                   "ends_at": format!("2025-01-14T{hour}:45:00Z")}),
        )
    }

    fn act(&self, action: &str, event: &str) {
        self.call(&format!("events_event.{action}"), json!({"id": event}))
            .unwrap_or_else(|e| panic!("{action}: {e}"));
    }

    fn taken(&self, event: &str, hour: u32) -> bool {
        match self.book(event, hour) {
            Ok(_) => false,
            Err(e) => {
                assert!(e.contains("already in use"), "{e}");
                true
            }
        }
    }
}

#[test]
fn a_cancelled_event_gives_its_hall_back() {
    let e = Events::of(&Bundled.fetch("events").unwrap(), "marketplace");
    let talk = e.event("Talk");
    let concert = e.event("Concert");
    let reading = e.event("Reading");
    let other = e.event("Other");
    e.book(&talk, 18).unwrap();
    assert!(e.taken(&concert, 18), "a draft event holds its hall");
    e.act("cancel_draft", &talk);
    assert!(!e.taken(&concert, 18), "cancelled from draft");
    e.act("announce", &concert);
    assert!(e.taken(&reading, 18), "an announced event holds its hall");
    e.act("cancel_announced", &concert);
    assert!(!e.taken(&reading, 18), "cancelled after it was announced");
    // An item added to an announced event, and an event that was held, keep the hall.
    e.act("announce", &reading);
    e.book(&reading, 20).unwrap();
    assert!(e.taken(&other, 20));
    e.act("mark_done", &reading);
    assert!(e.taken(&other, 18));
    assert!(e.taken(&other, 20));
}

#[test]
fn an_upgrade_frees_the_halls_of_events_cancelled_before() {
    let e = Events::of(include_str!("fixtures/events-0.2.0.toml"), "upload");
    let gone = e.event("Gone");
    let on = e.event("On");
    let next = e.event("Next");
    e.book(&gone, 18).unwrap();
    e.book(&on, 20).unwrap();
    e.act("cancel_draft", &gone);
    e.act("announce", &on);
    assert!(e.taken(&next, 18), "the fault of the old package");
    e.inst
        .update_outcome("events", "test")
        .unwrap_or_else(|e| panic!("upgrade: {e}"));
    assert!(!e.taken(&next, 18), "cancelled before the upgrade");
    assert!(e.taken(&next, 20), "the announced event keeps its hall");
    e.act("cancel_announced", &on);
    assert!(!e.taken(&next, 20));
}
