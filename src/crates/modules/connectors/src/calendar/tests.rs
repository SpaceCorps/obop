use super::*;
fn at(iso: &str) -> i64 {
    iso.parse::<Timestamp>().unwrap().as_second()
}
fn now() -> i64 {
    at("2027-03-14T00:00:00Z")
}
fn share(c: &Calendar, who: &str, tz: &str) {
    c.run(
        who,
        "configure",
        &json!({"profile":{"open":540,"close":1020,"zone":tz,"shared":true}}),
        now(),
    )
    .unwrap();
}
fn week() -> J {
    json!({"people":["bea"],"day":"2027-03-15","duration":45})
}
fn booking(start: i64) -> J {
    json!({"people":["bea"],"title":"Budget","start":start,"duration":45})
}
#[test]
fn shared_hours_use_local_dst_and_titles_only_go_to_participants() {
    let db = obop_storage::open("memory:").unwrap();
    let c = Calendar {
        db: &*db,
        providers: &[],
    };
    assert!(c.run("ada", "week", &week(), now()).is_err());
    share(&c, "bea", "America/New_York");
    share(&c, "ada", "Europe/Stockholm");
    let start = at("2027-03-15T13:00:00Z");
    let before = c.run("ada", "week", &week(), now()).unwrap();
    assert_eq!(before["slots"][0], start);
    assert_eq!(before["slots"].as_array().unwrap().len(), 50);
    assert!(c.run("ada", "book", &booking(start - 900), now()).is_err());
    let saved = c.run("ada", "book", &booking(start), now()).unwrap();
    let other = c.run("cam", "week", &week(), now()).unwrap();
    assert!(!other.to_string().contains("Budget"));
    assert!(!other.to_string().contains("ada"));
    assert!(other["agenda"][0]["details"].is_null());
    assert_eq!(other["slots"][0], start + 2700);
    let own = c
        .run(
            "bea",
            "week",
            &json!({"day":"2027-03-15","duration":30}),
            now(),
        )
        .unwrap();
    assert_eq!(own["agenda"][0]["details"]["title"], "Budget");
    assert!(c.run("bea", "cancel", &saved, now()).is_err());
    c.run("ada", "cancel", &saved, now()).unwrap();
    assert_eq!(c.run("ada", "week", &week(), now()).unwrap(), before);
}
#[test]
fn concurrent_bookings_for_one_guest_have_one_winner() {
    let db = obop_storage::open("memory:").unwrap();
    share(
        &Calendar {
            db: &*db,
            providers: &[],
        },
        "bea",
        "UTC",
    );
    let jobs: Vec<_> = ["ada", "cam"]
        .map(|who| {
            let db = db.clone();
            std::thread::spawn(move || {
                Calendar {
                    db: &*db,
                    providers: &[],
                }
                .run(who, "book", &booking(at("2027-03-15T10:00:00Z")), now())
            })
        })
        .into_iter()
        .collect();
    assert_eq!(
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .filter(Result::is_ok)
            .count(),
        1
    );
}
#[test]
fn unavailable_provider_prevents_suggestions_and_bookings() {
    struct Offline;
    impl CalendarProvider for Offline {
        fn name(&self) -> &'static str {
            "offline"
        }
        fn events(&self, account: &str, _: Span, personal: bool) -> Result<Vec<External>, String> {
            if account == "bea" {
                assert!(!personal);
                Err("secret".into())
            } else {
                Ok(vec![])
            }
        }
    }
    let db = obop_storage::open("memory:").unwrap();
    let c = Calendar {
        db: &*db,
        providers: &[&Offline],
    };
    share(&c, "bea", "UTC");
    let result = c.run("ada", "week", &week(), now()).unwrap();
    assert_eq!(result["unavailable"], json!(["bea"]));
    assert_eq!(result["slots"], json!([]));
    assert!(
        c.run("ada", "book", &booking(at("2027-03-15T11:00:00Z")), now())
            .is_err()
    );
}
#[test]
fn google_handles_all_day_dst_transparency_declines_and_bad_data() {
    let page = json!({"timeZone":"America/New_York","items":[
        {"summary":"Travel","start":{"date":"2027-03-14"},"end":{"date":"2027-03-15"}},
        {"summary":"FYI","transparency":"transparent","start":{"dateTime":"2027-03-15T10:00:00-04:00"},"end":{"dateTime":"2027-03-15T11:00:00-04:00"}},
        {"status":"cancelled"},{"attendees":[{"self":true,"responseStatus":"declined"}]}
    ]});
    let v = google::parse(&page, false).unwrap();
    assert_eq!(v.len(), 2);
    assert!(v[0].title.is_none());
    assert_eq!(v[0].time.end - v[0].time.start, 23 * 3600);
    assert!(!v[1].busy);
    assert!(google::parse(&json!({"timeZone":"UTC","items":[{}]}), true).is_err());
}
