//! D105 Decision 4 (c), Q185: the start itself refuses a platform zone that the database does not
//! list. The check is tested in `obop-commands`; this test shows that the binary calls it.
//!
//! Needs `OBOP_TEST_POSTGRES_URL`. It also needs a zone that obop accepts and the server's
//! `pg_timezone_names` lacks: some builds of PostgreSQL leave out old zone aliases. Against a
//! server that lists them all there is nothing to refuse, and the test says so and stops.

use std::process::{Command, Output};

/// Old IANA names that obop's zone data holds.
const ALIASES: [&str; 6] = [
    "America/Buenos_Aires",
    "Asia/Calcutta",
    "Europe/Kiev",
    "US/Eastern",
    "Asia/Saigon",
    "America/Godthab",
];

fn start(url: &str, pushdown: &str, zone: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_obop"))
        .env_remove("OBOP_DATABASE_URL")
        .env_remove("OBOP_QUERY_COLLATION")
        .env_remove("OBOP_CURRENCY")
        .env_remove("OBOP_TOKEN")
        .env("OBOP_QUERY_PUSHDOWN", pushdown)
        .env("OBOP_ZONE", zone)
        // The dev token, so that a start that gets past the check ends with success.
        .args(["commands", "--db", url, "--dev-auth"])
        .output()
        .expect("run obop")
}

#[test]
fn a_zone_the_database_does_not_list_stops_the_start_with_the_pushdown_on() {
    let Some(db) = obop_storage::testing::TestDb::new() else {
        eprintln!("OBOP_TEST_POSTGRES_URL is not set: the start check test is skipped");
        return;
    };
    let names: Vec<String> = ALIASES.iter().map(|z| z.to_string()).collect();
    let missing = obop_storage::open(db.url())
        .unwrap()
        .unknown_time_zones(&names)
        .unwrap()
        .expect("PostgreSQL lists its zones");
    let Some(zone) = missing.first() else {
        eprintln!("this server lists every old alias: the start check has nothing to refuse");
        return;
    };

    let on = start(db.url(), "on", zone);
    let said = String::from_utf8_lossy(&on.stderr);
    assert!(!on.status.success(), "{zone} must stop the start: {said}");
    assert!(
        said.contains("OBOP_ZONE")
            && said.contains(zone.as_str())
            && said.contains("pg_timezone_names"),
        "{said}"
    );

    // With the switch off nothing is asked, and a zone the database lists passes with it on.
    for (pushdown, zone) in [("off", zone.as_str()), ("on", "Europe/Stockholm")] {
        let out = start(db.url(), pushdown, zone);
        assert!(
            out.status.success(),
            "pushdown {pushdown}, {zone}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
