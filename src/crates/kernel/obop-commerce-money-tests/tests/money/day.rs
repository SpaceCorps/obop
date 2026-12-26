//! The shop's day is the day in the instance's time zone: the order's date and number, and the
//! first and last day of a code.

use crate::shop::{env, now};
use obop_commands::Value;
use obop_values::{Instant, ZoneDb, Zones};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Two zones, one of which is always on another date than UTC.
fn a_zone_on_another_day() -> Zones {
    let zone = if now() % 86_400 >= 10 * 3_600 {
        "Pacific/Kiritimati"
    } else {
        "Pacific/Pago_Pago"
    };
    Zones::new(Arc::new(ZoneDb::bundled()), zone).unwrap()
}

#[test]
fn an_order_and_a_code_take_the_day_of_the_instance() {
    let zones = a_zone_on_another_day();
    let at = Instant::from_secs(i64::try_from(now()).unwrap()).unwrap();
    let (here, utc) = (zones.today(at), Zones::default().today(at));
    assert_ne!(here, utc, "the fixture must be on another day");
    let e = env("manual");
    e.d.set_zones(zones);
    e.command(
        &e.manager(),
        "ecommerce_discount_code.create",
        Value::Map(BTreeMap::from([
            ("code".to_string(), Value::text("TODAY")),
            ("kind".to_string(), Value::text("fixed")),
            ("value".to_string(), Value::Int(100)),
            ("starts_on".to_string(), Value::text(&here)),
            ("ends_on".to_string(), Value::text(&here)),
            ("active".to_string(), Value::Bool(true)),
        ])),
    )
    .unwrap();
    let r = e.buy("sencha-green-tea", "1", "manual", &[("code", "TODAY")]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (_, o) = e.last_order();
    assert_eq!(o["placed_on"], here.as_str());
    assert_eq!(o["discount_total"], 100);
    let number = o["number"].as_str().unwrap();
    assert!(
        number.starts_with(&format!("W{}-", here.replace('-', ""))),
        "{number}"
    );
}
