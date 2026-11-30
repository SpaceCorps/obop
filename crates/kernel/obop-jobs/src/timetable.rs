//! Timetables and zones (D100, J2): when a schedule's slots fall.
//!
//! A timetable is a five-field cron expression, one of the macros `@hourly`, `@daily`, `@weekly`,
//! `@monthly` and `@yearly`, or `@every <duration>`. A cron expression is read on the wall clock
//! of a named IANA zone, taken from the time zone database that is compiled into the binary (the
//! same one `obop-values` uses, D72), never from the system.
//!
//! A *slot* is a UTC instant at which a timetable says to fire. [`Timetable::next_after`] gives
//! the first slot after an instant. Across a daylight saving change it follows the rule of Vixie
//! cron, which pg_cron descends from:
//!
//! * A local time that does not exist (the hour skipped when the clocks go forward) fires once, at
//!   the first instant after the gap, unless the minute or the hour field starts with `*`.
//! * A local time that occurs twice (the hour repeated when they go back) fires once, at its first
//!   occurrence, unless the minute or the hour field starts with `*`.
//! * A timetable whose minute or hour field starts with `*` (`* * * * *`, `*/15 * * * *`,
//!   `0 * * * *`) counts real time: it fires in both passes through a repeated hour and not at
//!   all in a skipped one, so a per-minute schedule makes 1,500 slots on a day of 25 hours and
//!   1,380 on a day of 23.
//!
//! An `@every` timetable counts real time from the schedule's anchor and ignores the zone.

use crate::types::{JobError, Ms};
use jiff::civil::{Date, DateTime};
use jiff::tz::{TimeZone, TimeZoneDatabase};
use jiff::{Span, Timestamp};
use std::fmt;

/// The shortest and the longest `@every` period.
pub const MIN_EVERY_MS: u64 = 1_000;
pub const MAX_EVERY_MS: u64 = 31 * 24 * 3_600_000;
/// A cron expression is searched at most this many years ahead of the instant asked about
/// (29 February on a Monday needs eight).
const HORIZON_YEARS: i16 = 12;
/// The most zone transitions one search crosses (about fifty years of daylight saving time).
const MAX_SEGMENTS: usize = 120;

fn invalid(msg: impl Into<String>) -> JobError {
    JobError::Invalid(msg.into())
}

/// A time zone of the bundled IANA database.
#[derive(Clone)]
pub struct Zone {
    name: String,
    tz: TimeZone,
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Zone({})", self.name)
    }
}

impl Zone {
    /// The zone with an IANA name (any case; the canonical spelling is kept). The name is checked
    /// the way `obop-values` checks it.
    pub fn get(name: &str) -> Result<Zone, JobError> {
        let bad = || {
            invalid(format!(
                "{name:?} is not a time zone of the bundled IANA database (use a name such as Europe/Stockholm or UTC)"
            ))
        };
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-+/".contains(&c))
        {
            return Err(bad());
        }
        let tz = TimeZoneDatabase::bundled().get(name).map_err(|_| bad())?;
        let canon = tz.iana_name().ok_or_else(bad)?.to_string();
        Ok(Zone { name: canon, tz })
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// One field of a cron expression as a set of values.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    mask: u64,
    /// The text began with `*`.
    star: bool,
}

impl Field {
    fn has(&self, v: i64) -> bool {
        (0..64).contains(&v) && self.mask & (1u64 << v) != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cron {
    minute: Field,
    hour: Field,
    dom: Field,
    /// `$` in the day-of-month field: the last day of the month.
    dom_last: bool,
    month: Field,
    dow: Field,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Every { period_ms: u64 },
    Cron(Cron),
}

/// A parsed timetable. Equal text gives an equal timetable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timetable {
    text: String,
    kind: Kind,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl Timetable {
    /// Read a timetable. Leading, trailing and repeated spaces are dropped; the stored text is
    /// the cleaned one.
    pub fn parse(text: &str) -> Result<Timetable, JobError> {
        let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.is_empty() || clean.len() > 100 || clean.chars().any(char::is_control) {
            return Err(invalid(
                "a timetable is 1 to 100 characters: five cron fields, a macro such as @daily, or @every 5m",
            ));
        }
        if let Some(rest) = clean.strip_prefix("@every") {
            let rest = rest.trim();
            let period_ms = parse_every(rest)?;
            return Ok(Timetable {
                text: format!("@every {rest}"),
                kind: Kind::Every { period_ms },
            });
        }
        let expr = match clean.as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other if other.starts_with('@') => {
                return Err(invalid(format!(
                    "{other:?} is not a timetable macro (@hourly, @daily, @weekly, @monthly, @yearly) or @every"
                )));
            }
            other => other,
        };
        let fields: Vec<&str> = expr.split(' ').collect();
        if fields.len() != 5 {
            return Err(invalid(
                "a cron timetable has five fields: minute hour day-of-month month day-of-week",
            ));
        }
        let minute = field("minute", fields[0], 0, 59, &[], 0, false)?.0;
        let hour = field("hour", fields[1], 0, 23, &[], 0, false)?.0;
        let (dom, dom_last) = field("day-of-month", fields[2], 1, 31, &[], 0, true)?;
        let month = field("month", fields[3], 1, 12, &MONTHS, 1, false)?.0;
        let mut dow = field("day-of-week", fields[4], 0, 7, &DAYS, 0, false)?.0;
        // 7 is Sunday too.
        if dow.mask & (1 << 7) != 0 {
            dow.mask = (dow.mask & !(1 << 7)) | 1;
        }
        let cron = Cron {
            minute,
            hour,
            dom,
            dom_last,
            month,
            dow,
        };
        cron.check_possible()?;
        Ok(Timetable {
            text: clean,
            kind: Kind::Cron(cron),
        })
    }

    /// The cleaned text, which parses back to the same timetable.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The first slot after `after_ms` (a slot at `after_ms` itself is not after it), in `zone`.
    /// `anchor_ms` is where an `@every` timetable counts from: its slots are `anchor + n *
    /// period` for n of 1 and up. `None` when no slot falls within the horizon (about twelve
    /// years for a cron timetable).
    pub fn next_after(&self, zone: &Zone, anchor_ms: Ms, after_ms: Ms) -> Option<Ms> {
        match &self.kind {
            Kind::Every { period_ms } => {
                let first = anchor_ms.checked_add(*period_ms)?;
                if after_ms < first {
                    return Some(first);
                }
                let n = (after_ms - anchor_ms) / period_ms + 1;
                anchor_ms.checked_add(n.checked_mul(*period_ms)?)
            }
            Kind::Cron(c) => c.next_after(&zone.tz, after_ms),
        }
    }
}

fn parse_every(s: &str) -> Result<u64, JobError> {
    let bad = || {
        invalid(
            "@every takes a duration of whole units s, m, h and d, such as 90s, 5m or 1h30m, \
             from 1 second to 31 days",
        )
    };
    if s.is_empty() {
        return Err(bad());
    }
    let mut total: u64 = 0;
    let mut digits = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let unit: u64 = match c {
            's' => 1_000,
            'm' => 60_000,
            'h' => 3_600_000,
            'd' => 86_400_000,
            _ => return Err(bad()),
        };
        let n: u64 = digits.parse().map_err(|_| bad())?;
        digits.clear();
        total = n
            .checked_mul(unit)
            .and_then(|v| total.checked_add(v))
            .ok_or_else(bad)?;
    }
    if !digits.is_empty() || !(MIN_EVERY_MS..=MAX_EVERY_MS).contains(&total) {
        return Err(bad());
    }
    Ok(total)
}

/// Parse one cron field. `names` are the three-letter names that stand for `name_base`,
/// `name_base + 1` and so on. Returns the field and whether `$` (the last day) was given.
fn field(
    what: &str,
    text: &str,
    min: i64,
    max: i64,
    names: &[&str],
    name_base: i64,
    allow_last: bool,
) -> Result<(Field, bool), JobError> {
    let bad = |why: &str| invalid(format!("the {what} field {text:?} is wrong: {why}"));
    let value = |s: &str| -> Result<i64, JobError> {
        let v = if s.bytes().all(|b| b.is_ascii_digit()) && !s.is_empty() {
            s.parse::<i64>().map_err(|_| bad("a number is too large"))?
        } else {
            let lower = s.to_ascii_lowercase();
            let at = names
                .iter()
                .position(|n| *n == lower)
                .ok_or_else(|| bad(&format!("{s:?} is not a value of this field")))?;
            name_base + at as i64
        };
        if !(min..=max).contains(&v) {
            return Err(bad(&format!("{v} is outside {min} to {max}")));
        }
        Ok(v)
    };
    let mut mask = 0u64;
    let mut last = false;
    for item in text.split(',') {
        if item.is_empty() {
            return Err(bad("an empty item"));
        }
        if item == "$" && allow_last {
            last = true;
            continue;
        }
        let (range, step) = match item.split_once('/') {
            Some((r, s)) => {
                let step: i64 = s
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| bad("a step is a whole number of 1 or more"))?;
                (r, step)
            }
            None => (item, 1),
        };
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let v = value(range)?;
            // `5/15` runs from 5 to the end of the field in steps of 15.
            (v, if item.contains('/') { max } else { v })
        };
        if lo > hi {
            return Err(bad("a range runs from the smaller value to the larger"));
        }
        let mut v = lo;
        while v <= hi {
            mask |= 1u64 << v;
            // A step past the end of the field (`1/9223372036854775807`) selects the start only.
            match v.checked_add(step) {
                Some(n) => v = n,
                None => break,
            }
        }
    }
    if mask == 0 && !last {
        return Err(bad("it selects nothing"));
    }
    Ok((
        Field {
            mask,
            star: text.starts_with('*'),
        },
        last,
    ))
}

impl Cron {
    /// Reject an expression that can never fire (`0 0 31 2 *`): it would sit in the table for ever.
    fn check_possible(&self) -> Result<(), JobError> {
        let and_mode = self.dom.star || self.dow.star;
        if and_mode && !self.dom.star {
            // Only day-of-month restricts days: some selected month must have such a day.
            let ok = (1..=12).any(|m| {
                self.month.has(m) && {
                    let days = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m as usize - 1];
                    self.dom_last || (1..=days).any(|d| self.dom.has(d))
                }
            });
            if !ok {
                return Err(invalid(
                    "this timetable never fires: no selected month has a selected day",
                ));
            }
        }
        Ok(())
    }

    fn day_ok(&self, d: Date) -> bool {
        if !self.month.has(i64::from(d.month())) {
            return false;
        }
        let dom =
            self.dom.has(i64::from(d.day())) || (self.dom_last && d.day() == d.days_in_month());
        let dow = self.dow.has(i64::from(d.weekday().to_sunday_zero_offset()));
        if self.dom.star || self.dow.star {
            dom && dow
        } else {
            dom || dow
        }
    }

    fn next_time(&self, h0: i8, m0: i8) -> Option<(i8, i8)> {
        for h in h0..24 {
            if !self.hour.has(i64::from(h)) {
                continue;
            }
            let start = if h == h0 { m0 } else { 0 };
            for m in start..60 {
                if self.minute.has(i64::from(m)) {
                    return Some((h, m));
                }
            }
        }
        None
    }

    /// The first civil minute at or after `from` that the expression names.
    fn next_civil(&self, from: DateTime) -> Option<DateTime> {
        let limit = from.year().checked_add(HORIZON_YEARS)?;
        let mut date = from.date();
        let mut first = true;
        loop {
            if date.year() > limit {
                return None;
            }
            if self.day_ok(date) {
                let (h0, m0) = if first {
                    (from.hour(), from.minute())
                } else {
                    (0, 0)
                };
                if let Some((h, m)) = self.next_time(h0, m0) {
                    return Some(date.at(h, m, 0, 0));
                }
            }
            first = false;
            date = if self.month.has(i64::from(date.month())) {
                date.tomorrow().ok()?
            } else {
                // A month that is not selected is skipped whole.
                date.first_of_month()
                    .checked_add(Span::new().months(1))
                    .ok()?
            };
        }
    }

    /// Counts real time through a daylight saving change (see the module text).
    fn counts_real_time(&self) -> bool {
        self.minute.star || self.hour.star
    }

    fn next_after(&self, tz: &TimeZone, after_ms: Ms) -> Option<Ms> {
        let after = Timestamp::from_millisecond(i64::try_from(after_ms).ok()?).ok()?;
        let real = self.counts_real_time();
        let mut offset = tz.to_offset(after);
        let mut transitions = tz.following(after);
        // The first civil minute that is after `after`.
        let mut cs = minute_after(offset.to_datetime(after))?;
        if !real {
            // Asked from inside the second pass of a repeated hour: its civil minutes belong to
            // the first pass, which has gone by, so the search starts after them.
            let probe =
                Timestamp::from_millisecond(i64::try_from(after_ms).ok()?.checked_add(1)?).ok()?;
            if let Some(p) = tz.preceding(probe).next() {
                let before =
                    tz.to_offset(Timestamp::from_second(p.timestamp().as_second() - 1).ok()?);
                if before.seconds() > p.offset().seconds() {
                    cs = cs.max(before.to_datetime(p.timestamp()));
                }
            }
        }
        for _ in 0..MAX_SEGMENTS {
            let next = transitions.next();
            let m = self.next_civil(cs)?;
            let at = offset.to_timestamp(m).ok()?;
            let before_end = next.as_ref().is_none_or(|t| at < t.timestamp());
            if before_end {
                return u64::try_from(at.as_millisecond()).ok();
            }
            let t = next?;
            let new = t.offset();
            let (o, n) = (offset.seconds(), new.seconds());
            if n > o {
                // A gap: the civil minutes from T+old to T+new do not exist. A fixed-time
                // timetable that names one of them fires once, at T.
                let gap_end = new.to_datetime(t.timestamp());
                if !real && m < gap_end {
                    return u64::try_from(t.timestamp().as_millisecond()).ok();
                }
                cs = gap_end;
            } else if n < o {
                // A fold: the civil minutes from T+new to T+old come twice. Real-time timetables
                // take both passes; the others only the first, which has gone by.
                cs = if real {
                    new.to_datetime(t.timestamp())
                } else {
                    offset.to_datetime(t.timestamp())
                };
            }
            offset = new;
        }
        None
    }
}

/// The civil minute after the one `dt` is in.
fn minute_after(dt: DateTime) -> Option<DateTime> {
    let floor = dt.date().at(dt.hour(), dt.minute(), 0, 0);
    floor.checked_add(Span::new().minutes(1)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str) -> Ms {
        s.parse::<Timestamp>().unwrap().as_millisecond() as u64
    }

    fn zone(n: &str) -> Zone {
        Zone::get(n).unwrap()
    }

    fn next(expr: &str, z: &str, after: &str) -> String {
        let t = Timetable::parse(expr).unwrap();
        let n = t
            .next_after(&zone(z), 0, ms(after))
            .map(|v| Timestamp::from_millisecond(v as i64).unwrap().to_string());
        n.unwrap_or_else(|| "none".into())
    }

    #[test]
    fn the_text_is_cleaned_and_bad_text_is_refused_with_a_reason() {
        assert_eq!(
            Timetable::parse("  */5   *  * * * ").unwrap().as_str(),
            "*/5 * * * *"
        );
        assert_eq!(
            Timetable::parse("@every   90s").unwrap().as_str(),
            "@every 90s"
        );
        for bad in [
            "",
            "* * * *",
            "* * * * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * 32 * *",
            "* * * 13 *",
            "* * * * 8",
            "5-2 * * * *",
            "*/0 * * * *",
            "a * * * *",
            "* * * * x",
            "@sometimes",
            "@every",
            "@every 0s",
            "@every 5",
            "@every 5x",
            "@every 40d",
            "0 0 31 2 *",
            "0 0 30 2 *",
            "$ * * * *",
            "1,,2 * * * *",
        ] {
            assert!(Timetable::parse(bad).is_err(), "{bad:?} should be refused");
        }
        for good in [
            "0 0 29 2 *",
            "0 0 31 1,3,5,7,8,10,12 *",
            "0 0 $ * *",
            "0 0 1-5/2 jan-mar mon-fri",
            "30 2 * * 7",
            "@hourly",
            "@daily",
            "@weekly",
            "@monthly",
            "@yearly",
            "@every 1h30m",
            "@every 1s",
            "@every 31d",
        ] {
            assert!(Timetable::parse(good).is_ok(), "{good:?} should be read");
        }
    }

    #[test]
    fn a_zone_must_be_in_the_bundled_database() {
        assert_eq!(
            Zone::get("europe/stockholm").unwrap().name(),
            "Europe/Stockholm"
        );
        assert_eq!(Zone::get("UTC").unwrap().name(), "UTC");
        for bad in [
            "",
            "Mars/Olympus",
            "Europe/Stock holm",
            "../etc/passwd",
            &"x".repeat(65),
        ] {
            assert!(Zone::get(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_counts_from_the_anchor_and_ignores_the_zone() {
        let t = Timetable::parse("@every 5m").unwrap();
        let z = zone("Europe/Stockholm");
        assert_eq!(t.next_after(&z, 1_000, 0), Some(301_000));
        assert_eq!(t.next_after(&z, 1_000, 301_000), Some(601_000));
        assert_eq!(t.next_after(&z, 1_000, 300_999), Some(301_000));
        assert_eq!(t.next_after(&z, 1_000, 10_000_000), Some(10_201_000));
    }

    #[test]
    fn plain_cron_in_a_zone() {
        // 08:30 in Stockholm is 07:30 UTC in winter and 06:30 UTC in summer.
        assert_eq!(
            next("30 8 * * *", "Europe/Stockholm", "2026-01-10T12:00:00Z"),
            "2026-01-11T07:30:00Z"
        );
        assert_eq!(
            next("30 8 * * *", "Europe/Stockholm", "2026-07-10T12:00:00Z"),
            "2026-07-11T06:30:00Z"
        );
        // A slot is never its own successor.
        assert_eq!(
            next("30 8 * * *", "UTC", "2026-01-10T08:30:00Z"),
            "2026-01-11T08:30:00Z"
        );
        assert_eq!(
            next("30 8 * * *", "UTC", "2026-01-10T08:29:59.999Z"),
            "2026-01-10T08:30:00Z"
        );
        // A zone with a half hour offset.
        assert_eq!(
            next("0 0 * * *", "Asia/Kolkata", "2026-01-10T12:00:00Z"),
            "2026-01-10T18:30:00Z"
        );
    }

    #[test]
    fn a_daily_0230_over_the_hour_that_is_skipped_fires_once_after_the_gap() {
        // Europe/Stockholm, 2026-03-29: at 02:00 CET the clocks go to 03:00 CEST (01:00 UTC).
        // 02:30 does not exist that day.
        assert_eq!(
            next("30 2 * * *", "Europe/Stockholm", "2026-03-28T01:30:00Z"),
            "2026-03-29T01:00:00Z"
        );
        // The slot after it is the next day's 02:30 CEST = 00:30 UTC.
        assert_eq!(
            next("30 2 * * *", "Europe/Stockholm", "2026-03-29T01:00:00Z"),
            "2026-03-30T00:30:00Z"
        );
        // 02:30 the day before was 01:30 UTC.
        assert_eq!(
            next("30 2 * * *", "Europe/Stockholm", "2026-03-27T12:00:00Z"),
            "2026-03-28T01:30:00Z"
        );
    }

    #[test]
    fn several_minutes_of_the_gap_make_one_slot() {
        // 02:00 and 02:30 both fall in the gap, and 03:00 is the first minute after it: all three
        // are the same instant, which is one slot.
        let t = Timetable::parse("0,30 2,3 * * *").unwrap();
        let z = zone("Europe/Stockholm");
        let a = t.next_after(&z, 0, ms("2026-03-28T12:00:00Z")).unwrap();
        assert_eq!(a, ms("2026-03-29T01:00:00Z"));
        let b = t.next_after(&z, 0, a).unwrap();
        assert_eq!(b, ms("2026-03-29T01:30:00Z"), "03:30 CEST");
    }

    #[test]
    fn a_daily_0230_over_the_hour_that_repeats_fires_once_at_the_first_pass() {
        // Europe/Stockholm, 2026-10-25: at 03:00 CEST the clocks go back to 02:00 CET. 02:30
        // happens at 00:30 UTC (CEST) and again at 01:30 UTC (CET).
        assert_eq!(
            next("30 2 * * *", "Europe/Stockholm", "2026-10-24T12:00:00Z"),
            "2026-10-25T00:30:00Z"
        );
        // After the first pass the next slot is the next day, not the second pass.
        assert_eq!(
            next("30 2 * * *", "Europe/Stockholm", "2026-10-25T00:30:00Z"),
            "2026-10-26T01:30:00Z"
        );
        // Asked from inside the repeated hour, the second pass is not a slot either.
        assert_eq!(
            next("30 2 * * *", "Europe/Stockholm", "2026-10-25T01:00:00Z"),
            "2026-10-26T01:30:00Z"
        );
    }

    fn count(expr: &str, z: &str, from: &str, to: &str) -> usize {
        let t = Timetable::parse(expr).unwrap();
        let z = zone(z);
        let (mut at, end) = (ms(from) - 1, ms(to));
        let mut n = 0;
        while let Some(s) = t.next_after(&z, 0, at) {
            if s >= end {
                break;
            }
            n += 1;
            at = s;
        }
        n
    }

    #[test]
    fn a_per_minute_timetable_counts_real_time_through_both_changes() {
        // The local day of 2026-03-29 in Stockholm has 23 hours, that of 2026-10-25 has 25.
        assert_eq!(
            count(
                "* * * * *",
                "Europe/Stockholm",
                "2026-03-28T23:00:00Z",
                "2026-03-29T22:00:00Z"
            ),
            23 * 60
        );
        assert_eq!(
            count(
                "* * * * *",
                "Europe/Stockholm",
                "2026-10-24T22:00:00Z",
                "2026-10-25T23:00:00Z"
            ),
            25 * 60
        );
        assert_eq!(
            count(
                "* * * * *",
                "Europe/Stockholm",
                "2026-06-10T00:00:00Z",
                "2026-06-11T00:00:00Z"
            ),
            24 * 60
        );
    }

    #[test]
    fn an_hourly_timetable_fires_in_both_passes_of_the_repeated_hour() {
        // 0 * * * *: 25 slots in the long day (02:00 CEST and 02:00 CET both), 23 in the short.
        assert_eq!(
            count(
                "0 * * * *",
                "Europe/Stockholm",
                "2026-10-24T22:00:00Z",
                "2026-10-25T23:00:00Z"
            ),
            25
        );
        assert_eq!(
            count(
                "0 * * * *",
                "Europe/Stockholm",
                "2026-03-28T23:00:00Z",
                "2026-03-29T22:00:00Z"
            ),
            23
        );
        // The second pass is a slot.
        assert_eq!(
            next("0 * * * *", "Europe/Stockholm", "2026-10-25T00:00:00Z"),
            "2026-10-25T01:00:00Z"
        );
    }

    #[test]
    fn a_fixed_daily_timetable_makes_one_slot_every_local_day() {
        for (from, to) in [
            ("2026-03-28T23:00:00Z", "2026-03-29T22:00:00Z"),
            ("2026-10-24T22:00:00Z", "2026-10-25T23:00:00Z"),
        ] {
            for expr in ["30 2 * * *", "0 3 * * *", "0 0 * * *", "30 1 * * *"] {
                assert_eq!(
                    count(expr, "Europe/Stockholm", from, to),
                    1,
                    "{expr} {from}"
                );
            }
        }
    }

    #[test]
    fn month_ends_and_the_leap_day() {
        // Day 31 skips the short months.
        let t = Timetable::parse("0 0 31 * *").unwrap();
        let z = zone("UTC");
        let mut at = ms("2026-01-01T00:00:00Z");
        let mut seen = Vec::new();
        for _ in 0..7 {
            at = t.next_after(&z, 0, at).unwrap();
            seen.push(Timestamp::from_millisecond(at as i64).unwrap().to_string());
        }
        assert_eq!(
            seen,
            [
                "2026-01-31T00:00:00Z",
                "2026-03-31T00:00:00Z",
                "2026-05-31T00:00:00Z",
                "2026-07-31T00:00:00Z",
                "2026-08-31T00:00:00Z",
                "2026-10-31T00:00:00Z",
                "2026-12-31T00:00:00Z"
            ]
        );
        // `$` is the last day of every month, leap years included.
        let t = Timetable::parse("0 0 $ * *").unwrap();
        let mut at = ms("2027-12-31T00:00:00Z");
        let mut seen = Vec::new();
        for _ in 0..4 {
            at = t.next_after(&z, 0, at).unwrap();
            seen.push(Timestamp::from_millisecond(at as i64).unwrap().to_string());
        }
        assert_eq!(
            seen,
            [
                "2028-01-31T00:00:00Z",
                "2028-02-29T00:00:00Z",
                "2028-03-31T00:00:00Z",
                "2028-04-30T00:00:00Z"
            ]
        );
        // 29 February fires only in leap years: 2026 to 2028, then 2032.
        assert_eq!(
            next("0 0 29 2 *", "UTC", "2026-03-01T00:00:00Z"),
            "2028-02-29T00:00:00Z"
        );
        assert_eq!(
            next("0 0 29 2 *", "UTC", "2028-02-29T00:00:00Z"),
            "2032-02-29T00:00:00Z"
        );
        // Across a century that is not a leap year: 2096 to 2104.
        assert_eq!(
            next("0 0 29 2 *", "UTC", "2096-02-29T00:00:00Z"),
            "2104-02-29T00:00:00Z"
        );
    }

    #[test]
    fn a_local_leap_day_is_the_zones_own_day() {
        // 00:00 on 29 February in Stockholm is 23:00 UTC on the 28th.
        assert_eq!(
            next("0 0 29 2 *", "Europe/Stockholm", "2027-01-01T00:00:00Z"),
            "2028-02-28T23:00:00Z"
        );
    }

    #[test]
    fn day_of_month_and_day_of_week_follow_the_vixie_rule() {
        // Both restricted: either may match (the 13th, or a Friday).
        assert_eq!(
            next("0 0 13 * 5", "UTC", "2026-11-01T00:00:00Z"),
            "2026-11-06T00:00:00Z"
        );
        assert_eq!(
            next("0 0 13 * 5", "UTC", "2026-11-12T00:00:00Z"),
            "2026-11-13T00:00:00Z"
        );
        // One of them a star: both must match (every second day that is also a Friday).
        assert_eq!(
            next("0 0 13-19 * 5", "UTC", "2026-11-01T00:00:00Z"),
            "2026-11-06T00:00:00Z"
        );
        assert_eq!(
            next("0 0 13-19 * *", "UTC", "2026-11-01T00:00:00Z"),
            "2026-11-13T00:00:00Z"
        );
        assert_eq!(
            next("0 0 */2 * 5", "UTC", "2026-11-01T00:00:00Z"),
            "2026-11-13T00:00:00Z"
        );
        // 0 and 7 are both Sunday; names work.
        assert_eq!(
            next("0 0 * * 7", "UTC", "2026-11-28T00:00:00Z"),
            "2026-11-29T00:00:00Z"
        );
        assert_eq!(
            next("0 0 * * sun", "UTC", "2026-11-28T00:00:00Z"),
            "2026-11-29T00:00:00Z"
        );
        assert_eq!(
            next("0 0 1 mar *", "UTC", "2026-11-28T00:00:00Z"),
            "2027-03-01T00:00:00Z"
        );
    }

    #[test]
    fn a_huge_step_selects_the_start_and_does_not_overflow() {
        for t in [
            "* * * 1/9223372036854775807 *",
            "5/9223372036854775807 * * * *",
            "* * 1/9223372036854775807 * *",
            "*/9223372036854775807 * * * *",
        ] {
            assert!(Timetable::parse(t).is_ok(), "{t:?}");
        }
        assert_eq!(
            next(
                "5/9223372036854775807 * * * *",
                "UTC",
                "2026-11-28T10:07:00Z"
            ),
            "2026-11-28T11:05:00Z"
        );
        assert!(Timetable::parse("* * * * 1/99999999999999999999").is_err());
    }

    #[test]
    fn steps_lists_and_ranges() {
        assert_eq!(
            next("*/15 * * * *", "UTC", "2026-11-28T10:07:00Z"),
            "2026-11-28T10:15:00Z"
        );
        assert_eq!(
            next("5/20 * * * *", "UTC", "2026-11-28T10:06:00Z"),
            "2026-11-28T10:25:00Z"
        );
        assert_eq!(
            next("0 9-17/4 * * *", "UTC", "2026-11-28T10:06:00Z"),
            "2026-11-28T13:00:00Z"
        );
        assert_eq!(
            next("0 6,18 * * *", "UTC", "2026-11-28T10:06:00Z"),
            "2026-11-28T18:00:00Z"
        );
        assert_eq!(
            next("@weekly", "UTC", "2026-11-28T10:06:00Z"),
            "2026-11-29T00:00:00Z"
        );
        assert_eq!(
            next("@monthly", "UTC", "2026-11-28T10:06:00Z"),
            "2026-12-01T00:00:00Z"
        );
        assert_eq!(
            next("@yearly", "UTC", "2026-11-28T10:06:00Z"),
            "2027-01-01T00:00:00Z"
        );
    }

    #[test]
    fn a_zone_that_leaves_daylight_saving_in_a_gap_of_a_day_still_answers() {
        // Pacific/Apia skipped 30 December 2011 whole (UTC-10 to UTC+14).
        let t = Timetable::parse("0 12 30 12 *").unwrap();
        let z = zone("Pacific/Apia");
        let n = t.next_after(&z, 0, ms("2011-12-01T00:00:00Z"));
        assert_eq!(
            n.map(|v| Timestamp::from_millisecond(v as i64).unwrap().to_string()),
            Some("2011-12-30T10:00:00Z".to_string()),
            "the day does not exist: the slot is the first instant after the gap, 2011-12-31 00:00 local"
        );
    }
}
