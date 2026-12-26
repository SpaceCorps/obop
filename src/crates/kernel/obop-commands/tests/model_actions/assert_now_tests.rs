//! `now()` in an action's assertion (issue 276; D88 Decision 7, amendment of 2026-12-23): the
//! instant of the call, read once by the dispatcher in `call` and again in `approve`, never sent
//! by a client. A `datetime` field is compared with the instant itself and a `date` field with its
//! calendar day in the platform zone (D72, `OBOP_ZONE`).

use obop_commands::{CallError, Dispatcher, Principal, Response, Store, Surface, Value, Vault};
use obop_registry::{CommandDef, Effect, FieldDef as F, FieldKind, ModelDef, Module};
use obop_types::DataClass;
use obop_values::{Instant, ZoneDb, Zones};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

const U: &str = "tn.user";

fn f(name: &'static str) -> F {
    F::new(name, "d", DataClass::None, false, U)
}

fn model(name: &'static str, fields: Vec<F>, commands: Vec<CommandDef>) -> ModelDef {
    ModelDef {
        name,
        description: "d",
        read_group: U,
        write_group: U,
        access: None,
        fields,
        commands,
        ext: Default::default(),
    }
}

fn module() -> Module {
    let move_to = |name: &'static str, from: &'static str, to: &'static str| {
        CommandDef::new(name, name, U).transition("state", Some(from), to)
    };
    // A booking is played on its day or later, and cancelled on its day or before.
    let booking = model(
        "tn_booking",
        vec![
            f("day").kind(FieldKind::Date),
            f("state").select(&["confirmed", "played", "cancelled"]),
        ],
        vec![
            move_to("play", "confirmed", "played")
                .assertion_keyed(
                    "day <= now()",
                    "A booking is played on its day or later",
                    "not_before_day",
                )
                .approval(),
            move_to("play_dated", "confirmed", "played").assertion_keyed(
                "is_set(day) && day <= now()",
                "A booking needs a day before it is played",
                "dated",
            ),
            move_to("cancel", "confirmed", "cancelled")
                .assertion_keyed(
                    "day >= now()",
                    "A booking is cancelled on its day or before",
                    "not_after_day",
                )
                .approval(),
        ],
    );
    // A slot begins at its start or later; `begin_late` needs the start to have passed.
    let slot = model(
        "tn_slot",
        vec![
            f("starts_at").datetime(),
            f("state").select(&["open", "begun", "late"]),
        ],
        vec![
            move_to("begin", "open", "begun").assertion("starts_at <= now()"),
            move_to("begin_late", "open", "late").assertion("starts_at < now()"),
        ],
    );
    // A field named `now` stays a field: `now <= now()` reads the field against the clock.
    let note = model(
        "tn_note",
        vec![
            f("now").kind(FieldKind::Date),
            f("state").select(&["open", "closed"]),
        ],
        vec![move_to("close", "open", "closed").assertion("now <= now()")],
    );
    Module {
        id: "tn".into(),
        name: "Now".into(),
        models: vec![booking, slot, note],
        ..Module::default()
    }
}

struct Rig {
    d: Dispatcher,
    /// The clock the dispatcher reads, in seconds since the epoch.
    clock: Arc<AtomicI64>,
}

/// The rig over each store, its clock at `at` (RFC 3339).
fn each(at: &str, f: impl Fn(&Rig)) {
    let mut urls = vec!["memory:".to_string(), "sqlite::memory:".to_string()];
    if let Ok(u) = std::env::var("OBOP_TEST_POSTGRES_URL") {
        urls.push(u);
    }
    for url in urls {
        let module = module();
        let v = obop_registry::check_module(&module);
        assert!(v.is_empty(), "{v:?}");
        let store = Store::open(&url).unwrap();
        let d = Dispatcher::new();
        d.register_crud(&module, &store);
        for mo in &module.models {
            for c in &mo.commands {
                d.register_transition(&module, mo.name, c.name, &store);
            }
        }
        let clock = Arc::new(AtomicI64::new(0));
        let c = clock.clone();
        d.set_clock(Arc::new(move || c.load(Ordering::SeqCst)));
        let r = Rig { d, clock };
        r.at(at);
        f(&r);
    }
}

fn person() -> Principal {
    Principal::user("ann", &[U])
}

fn agent() -> Principal {
    Principal::agent("bot", &[U], &[U])
}

fn input(pairs: &[(&str, Value)]) -> Value {
    Value::Map(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

impl Rig {
    /// Move the clock to `at` (RFC 3339).
    fn at(&self, at: &str) {
        let s = Instant::parse(at).unwrap().micros() / 1_000_000;
        self.clock.store(s, Ordering::SeqCst);
    }

    fn call(&self, who: &Principal, c: &str, input: Value) -> Result<Response, CallError> {
        self.d
            .call(Surface::Rest, who, &mut Vault::new(), c, &input)
    }

    fn create(&self, model: &str, pairs: &[(&str, Value)]) -> String {
        match self
            .call(&person(), &format!("{model}.create"), input(pairs))
            .unwrap()
            .value
        {
            Value::Map(m) => match &m["id"] {
                Value::Text(t) => t.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    fn booking(&self, day: Option<&str>) -> String {
        match day {
            Some(day) => self.create("tn_booking", &[("day", Value::text(day))]),
            None => self.create("tn_booking", &[]),
        }
    }

    /// Run an action as a person: `Ok` or the text of the refusal.
    fn act(&self, model: &str, action: &str, id: &str) -> Result<(), String> {
        self.act_with(model, action, &[("id", Value::text(id))])
    }

    fn act_with(&self, model: &str, action: &str, pairs: &[(&str, Value)]) -> Result<(), String> {
        match self.call(&person(), &format!("{model}.{action}"), input(pairs)) {
            Ok(_) => Ok(()),
            Err(CallError::Handler(m)) => Err(m),
            Err(e) => panic!("{model}.{action}: {e:?}"),
        }
    }

    /// The state of a record, read as a person.
    fn state(&self, model: &str, id: &str) -> Value {
        let got = self
            .call(
                &person(),
                &format!("{model}.get"),
                input(&[("id", Value::text(id))]),
            )
            .unwrap()
            .value;
        match got {
            Value::Map(m) => m.get("state").cloned().unwrap_or(Value::Null),
            other => panic!("{other:?}"),
        }
    }
}

fn refused_with(r: Result<(), String>, text: &str) {
    match r {
        Err(m) => assert!(m.contains(text), "{m}"),
        Ok(()) => panic!("accepted; expected a refusal with {text:?}"),
    }
}

#[test]
fn a_date_is_compared_with_the_day_of_now_in_the_platform_zone_on_both_sides_of_midnight() {
    // Berlin is UTC+2 from March 29, 2026: 21:59:59 UTC is 23:59:59 there, 22:00 UTC midnight.
    each("2026-03-31T21:59:59Z", |r| {
        r.d.set_zones(Zones::new(Arc::new(ZoneDb::bundled()), "Europe/Berlin").unwrap());
        let march = r.booking(Some("2026-03-31"));
        let april = r.booking(Some("2026-04-01"));
        // One second before midnight in Berlin it is still March 31.
        refused_with(
            r.act("tn_booking", "play", &april),
            "A booking is played on its day or later",
        );
        assert_eq!(r.act("tn_booking", "play", &march), Ok(()));
        // At midnight in Berlin it is April 1, while UTC still says March 31.
        r.at("2026-03-31T22:00:00Z");
        assert_eq!(r.act("tn_booking", "play", &april), Ok(()));
        assert_eq!(r.state("tn_booking", &april), Value::text("played"));
    });
}

#[test]
fn the_platform_zone_decides_the_day_and_utc_is_the_default() {
    each("2026-03-31T22:00:00Z", |r| {
        let april = r.booking(Some("2026-04-01"));
        refused_with(
            r.act("tn_booking", "play", &april),
            "A booking is played on its day or later",
        );
        r.d.set_zones(Zones::new(Arc::new(ZoneDb::bundled()), "Europe/Berlin").unwrap());
        assert_eq!(r.act("tn_booking", "play", &april), Ok(()));
    });
}

#[test]
fn a_datetime_is_compared_with_the_instant_itself() {
    each("2026-03-31T12:00:00Z", |r| {
        let slot = |at: &str| r.create("tn_slot", &[("starts_at", Value::text(at))]);
        // Exactly now: `<=` holds and `<` does not.
        let exact = slot("2026-03-31T12:00:00Z");
        refused_with(
            r.act("tn_slot", "begin_late", &exact),
            "assertion failed: starts_at < now()",
        );
        assert_eq!(r.act("tn_slot", "begin", &exact), Ok(()));
        // One second later is not yet.
        let next = slot("2026-03-31T12:00:01Z");
        refused_with(
            r.act("tn_slot", "begin", &next),
            "assertion failed: starts_at <= now()",
        );
        // The day does not matter to a datetime: a second earlier has passed.
        let earlier = slot("2026-03-31T11:59:59Z");
        assert_eq!(r.act("tn_slot", "begin_late", &earlier), Ok(()));
    });
}

/// D88: unset is `Null`, and the language orders an empty value before every other (an empty
/// instant is before every instant, an empty text before every day). So an unset day passes
/// `day <= now()` and fails `day >= now()`; an author who needs a day writes `is_set(day)`.
#[test]
fn an_unset_date_is_before_every_day_unless_the_assertion_asks_for_one() {
    each("2026-03-31T12:00:00Z", |r| {
        let undated = r.booking(None);
        assert_eq!(r.act("tn_booking", "play", &undated), Ok(()));
        let undated = r.booking(None);
        refused_with(
            r.act("tn_booking", "cancel", &undated),
            "A booking is cancelled on its day or before",
        );
        refused_with(
            r.act("tn_booking", "play_dated", &undated),
            "A booking needs a day before it is played",
        );
        let dated = r.booking(Some("2026-03-30"));
        assert_eq!(r.act("tn_booking", "play_dated", &dated), Ok(()));
    });
}

#[test]
fn an_approved_action_is_checked_at_the_time_of_approval_not_of_the_proposal() {
    each("2026-03-31T12:00:00Z", |r| {
        let plan_of =
            |c: &str, id: &str| match r.call(&agent(), c, input(&[("id", Value::text(id))])) {
                Err(CallError::ApprovalRequired { plan_id }) => plan_id,
                other => panic!("expected a plan, got {other:?}"),
            };
        let approve = |plan: &str| match r.d.approve(&person(), &mut Vault::new(), plan) {
            Ok(_) => Ok(()),
            Err(CallError::Handler(m)) => Err(m),
            Err(e) => panic!("{e:?}"),
        };
        // Proposed on March 31 for April 1, when it could not run yet.
        let april = r.booking(Some("2026-04-01"));
        let play = plan_of("tn_booking.play", &april);
        // Proposed on March 31 for March 31, when it could run.
        let march = r.booking(Some("2026-03-31"));
        let cancel = plan_of("tn_booking.cancel", &march);
        assert_eq!(r.state("tn_booking", &april), Value::text("confirmed"));
        // A person approves both a day later.
        r.at("2026-04-01T12:00:00Z");
        assert_eq!(approve(&play), Ok(()));
        assert_eq!(r.state("tn_booking", &april), Value::text("played"));
        refused_with(
            approve(&cancel),
            "A booking is cancelled on its day or before",
        );
        assert_eq!(r.state("tn_booking", &march), Value::text("confirmed"));
    });
}

#[test]
fn a_field_named_now_is_a_field() {
    each("2026-03-31T12:00:00Z", |r| {
        let past = r.create("tn_note", &[("now", Value::text("2026-03-30"))]);
        let future = r.create("tn_note", &[("now", Value::text("2026-04-02"))]);
        assert_eq!(r.act("tn_note", "close", &past), Ok(()));
        refused_with(
            r.act("tn_note", "close", &future),
            "assertion failed: now <= now()",
        );
    });
}

#[test]
fn a_client_cannot_send_its_own_clock() {
    each("2026-03-31T12:00:00Z", |r| {
        let april = r.booking(Some("2026-04-01"));
        // The instant of 2030 under the key the dispatcher stamps, and as a plain `now`.
        let later = Instant::parse("2030-01-01T00:00:00Z").unwrap().micros();
        refused_with(
            r.act_with(
                "tn_booking",
                "play",
                &[
                    ("id", Value::text(&april)),
                    ("_actor_now", Value::Int(later)),
                    ("now", Value::text("2030-01-01")),
                ],
            ),
            "A booking is played on its day or later",
        );
        assert_eq!(r.state("tn_booking", &april), Value::text("confirmed"));
    });
}

/// The install gate: `now()` only in an action's assertion, and there only against a date or
/// datetime field.
#[test]
fn the_gate_refuses_now_outside_an_assertion_and_against_another_kind_of_field() {
    let refused = |m: ModelDef, want: &str| {
        let module = Module {
            id: "tn".into(),
            name: "Now".into(),
            models: vec![m],
            ..Module::default()
        };
        let v = obop_registry::check_module(&module);
        assert!(
            v.iter().any(|x| x.problem.contains(want)),
            "expected {want:?} in {v:?}"
        );
    };
    let only = "now() can be used only in the assertions of an action";
    // A computed field.
    refused(
        model(
            "tn_booking",
            vec![
                f("day").kind(FieldKind::Date),
                f("due").kind(FieldKind::Bool).computed("day <= now()"),
            ],
            vec![],
        ),
        only,
    );
    // The `when` of an effect.
    refused(
        model(
            "tn_booking",
            vec![
                f("day").kind(FieldKind::Date),
                f("note"),
                f("state").select(&["a", "b"]),
            ],
            vec![
                CommandDef::new("go", "Go", U)
                    .transition("state", Some("a"), "b")
                    .effect(
                        Effect::set_self("tn_booking", &[("note", "late")]).when("day <= now()"),
                    ),
            ],
        ),
        only,
    );
    // An assertion against a text, a number or no field at all.
    for (src, want) in [
        (
            "title <= now()",
            "now() is compared with a date or datetime field; tn_booking.title is a text field",
        ),
        (
            "qty < now()",
            "now() is compared with a date or datetime field; tn_booking.qty is a number field",
        ),
        (
            "now() > \"2026-01-01\"",
            "now() must be compared with a date or datetime field of the record",
        ),
    ] {
        refused(
            model(
                "tn_booking",
                vec![
                    f("title"),
                    f("qty").kind(FieldKind::Number),
                    f("state").select(&["a", "b"]),
                ],
                vec![
                    CommandDef::new("go", "Go", U)
                        .transition("state", Some("a"), "b")
                        .assertion(src),
                ],
            ),
            want,
        );
    }
}
