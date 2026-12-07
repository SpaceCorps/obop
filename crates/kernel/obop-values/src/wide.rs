//! Dates and instants over PostgreSQL's whole ranges (D104 Decisions 2 and 3, amended 2026-12-02,
//! OR-47 (e)): a `date` from 4714-11-24 BC to 5874897-12-31 AD, a `timestamptz` from 4714-11-24 BC
//! to 294276-12-31T23:59:59.999999 AD, and `infinity` and `-infinity` in both.
//!
//! Only a typed model (`layout = "typed"`) holds such values; every other model keeps the years
//! 0001 to 9999 of [`crate::datetime`], and nothing in this module is read for it.
//!
//! The text of a value is PostgreSQL's own under `DateStyle` ISO: `YYYY-MM-DD`, the year padded to
//! four digits and written in full when longer, ` BC` after a year before 1 AD (`0044-03-15 BC`;
//! year 1 BC is the year before 1 AD, there is no year 0), and an instant as its time in UTC in the
//! canonical form of D72 (`2026-03-29T01:30:00.000000Z`) with the same year and era rules. In the
//! years 0001 to 9999 the text is exactly what D72 writes.
//!
//! A value has one order key, a 128-bit count (days since 1970-01-01 for a date, microseconds since
//! 1970 for an instant), with `-infinity` below and `infinity` above every value. The in-memory
//! paths of a typed model compare and order by this key, never by the text (the text of year 10000
//! sorts before the text of year 9999). An instant needs more than 64 bits of microseconds
//! (PostgreSQL's last instant is about 29 years past the end of an `i64` count from 1970), which is
//! why the key is 128 bits.
//!
//! A bucket (`day`, `week`, `iso_week`, `month`, `quarter` or `year`) of such a value is also a
//! 128-bit key, the index of the period on the calendar (see [`bucket_of_days`]), with the two
//! infinities staying infinities, as PostgreSQL's `date_trunc` leaves them. Its label is written
//! by [`bucket_label`], ` BC` after the year of a period before 1 AD, `infinity` and `-infinity`
//! as such.

use crate::datetime::{Bucket, Instant, civil_from_days, days_from_civil, days_in_month, weekday};

/// The order key of `-infinity`.
pub const NEG_INF: i128 = i128::MIN;
/// The order key of `infinity`.
pub const POS_INF: i128 = i128::MAX;

const US_PER_DAY: i128 = 86_400_000_000;

/// PostgreSQL's first date, 4714-11-24 BC, and its last, 5874897-12-31 AD, as days since 1970.
pub fn min_days() -> i64 {
    days_from_civil(-4713, 11, 24)
}
pub fn max_days() -> i64 {
    days_from_civil(5_874_897, 12, 31)
}

/// The first instant, 4714-11-24T00:00:00 BC, and the last, 294276-12-31T23:59:59.999999, as
/// microseconds since 1970.
pub fn min_micros() -> i128 {
    i128::from(min_days()) * US_PER_DAY
}
pub fn max_micros() -> i128 {
    i128::from(days_from_civil(294_276, 12, 31)) * US_PER_DAY + US_PER_DAY - 1
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `YYYY-MM-DD` with a year of 4 to `max_year_digits` digits: the days since 1970 of the date and
/// whether it is BC, or `None`. The caller checks the range and that the text is the canonical
/// one.
fn civil(s: &str, max_year_digits: usize) -> Option<(i64, bool)> {
    let (s, bc) = match s.strip_suffix(" BC") {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let mut it = s.splitn(3, '-');
    let (y, m, d) = (it.next()?, it.next()?, it.next()?);
    if !all_digits(y) || !(4..=max_year_digits).contains(&y.len()) {
        return None;
    }
    if m.len() != 2 || d.len() != 2 || !all_digits(m) || !all_digits(d) {
        return None;
    }
    let year: i64 = y.parse().ok()?;
    let (month, day): (i64, i64) = (m.parse().ok()?, d.parse().ok()?);
    if year < 1 || !(1..=12).contains(&month) {
        return None;
    }
    let astro = if bc { 1 - year } else { year };
    if !(1..=days_in_month(astro, month)).contains(&day) {
        return None;
    }
    Some((days_from_civil(astro, month, day), bc))
}

/// `YYYY` of an astronomical year (1 BC is 0): four digits at least, the year of the era without
/// the era.
fn year_text(y: i64) -> String {
    if y >= 1 {
        format!("{y:04}")
    } else {
        format!("{:04}", 1 - y)
    }
}

fn era(y: i64) -> &'static str {
    if y >= 1 { "" } else { " BC" }
}

/// `YYYY-MM-DD` (or ` BC`) of a count of days since 1970.
fn civil_text(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{}-{m:02}-{d:02}{}", year_text(y), era(y))
}

/// The order key of a date in the canonical form (`2026-03-29`, `0044-03-15 BC`, `5874897-12-31`,
/// `infinity`, `-infinity`), or `None` for anything else, a date outside PostgreSQL's range
/// included.
pub fn date_key(s: &str) -> Option<i128> {
    match s {
        "infinity" => return Some(POS_INF),
        "-infinity" => return Some(NEG_INF),
        _ => {}
    }
    let (days, _) = civil(s, 7)?;
    if !(min_days()..=max_days()).contains(&days) || civil_text(days) != s {
        return None;
    }
    Some(i128::from(days))
}

/// The canonical text of the date with the order key `key`.
pub fn date_text(key: i128) -> String {
    match key {
        POS_INF => "infinity".into(),
        NEG_INF => "-infinity".into(),
        k => civil_text(k as i64),
    }
}

/// The order key of an instant in the canonical form
/// (`2026-03-29T01:30:00.000000Z`, `0044-03-15T10:00:00.000000Z BC`,
/// `294276-12-31T23:59:59.999999Z`, `infinity`, `-infinity`), or `None` for anything else, an
/// instant outside PostgreSQL's range included.
pub fn instant_key(s: &str) -> Option<i128> {
    match s {
        "infinity" => return Some(POS_INF),
        "-infinity" => return Some(NEG_INF),
        _ => {}
    }
    let (body, bc) = match s.strip_suffix(" BC") {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let body = body.strip_suffix('Z')?;
    let (date, time) = body.split_once('T')?;
    let (days, _) = civil(
        &if bc {
            format!("{date} BC")
        } else {
            date.to_string()
        },
        6,
    )?;
    let b = time.as_bytes();
    if b.len() != 15 || b[2] != b':' || b[5] != b':' || b[8] != b'.' {
        return None;
    }
    let part = |r: std::ops::Range<usize>| -> Option<i128> {
        let t = time.get(r)?;
        all_digits(t).then(|| t.parse().ok()).flatten()
    };
    let (h, mi, sec, us) = (part(0..2)?, part(3..5)?, part(6..8)?, part(9..15)?);
    if h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    let micros = i128::from(days) * US_PER_DAY + ((h * 60 + mi) * 60 + sec) * 1_000_000 + us;
    if !(min_micros()..=max_micros()).contains(&micros) {
        return None;
    }
    (instant_text(micros) == s).then_some(micros)
}

/// The canonical text of the instant with the order key `key`.
pub fn instant_text(key: i128) -> String {
    match key {
        POS_INF => return "infinity".into(),
        NEG_INF => return "-infinity".into(),
        _ => {}
    }
    let days = key.div_euclid(US_PER_DAY) as i64;
    let rest = key.rem_euclid(US_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    let (secs, us) = (rest / 1_000_000, rest % 1_000_000);
    let (h, mi, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    format!(
        "{}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{us:06}Z{}",
        year_text(y),
        era(y)
    )
}

// ---- input --------------------------------------------------------------------------------

const DATE_SHAPE: &str = "a date such as 2026-03-29, 0044-03-15 BC, 10000-01-01, infinity or -infinity (4714-11-24 BC to 5874897-12-31)";
const INSTANT_SHAPE: &str = "an RFC 3339 instant such as 2026-03-29T01:30:00Z, 0044-03-15T10:00:00Z BC, 294276-12-31T00:00:00Z, infinity or -infinity";

/// `infinity` or `-infinity` as PostgreSQL's input reads them: any case, and `+infinity`.
fn special(s: &str) -> Option<i128> {
    match s.to_ascii_lowercase().as_str() {
        "infinity" | "+infinity" => Some(POS_INF),
        "-infinity" => Some(NEG_INF),
        _ => None,
    }
}

/// The key of a date as a caller writes it: the canonical form of [`date_key`] (the form the
/// plain `date` kind takes, with the years of PostgreSQL's range and ` BC` added), and `infinity`
/// or `-infinity` in any case. The error says what a date is.
pub fn date_input(s: &str) -> Result<i128, String> {
    if let Some(k) = special(s) {
        return Ok(k);
    }
    date_key(s).ok_or_else(|| format!("it is not {DATE_SHAPE}"))
}

/// The key of an instant as a caller writes it: RFC 3339 with an offset or `Z` exactly as
/// [`Instant::parse`] reads it (so every text it takes means the same here), a year of four to six
/// digits, ` BC` after the instant for a year before 1 AD, and `infinity` or `-infinity` in any
/// case. The instant must lie within PostgreSQL's range once the offset is applied.
pub fn instant_input(s: &str) -> Result<i128, String> {
    if let Some(k) = special(s) {
        return Ok(k);
    }
    // The years 0001 to 9999 are D72's, with its own words for what is wrong. An instant that
    // D72 refuses only because the offset moves it past year 9999 or before year 1 (such as
    // 9999-12-31T23:00:00-05:00) is read on the wide path, which takes PostgreSQL's range.
    if !s.ends_with(" BC") && s.as_bytes().get(4) == Some(&b'-') {
        return match Instant::parse(s) {
            Ok(i) => Ok(i128::from(i.micros())),
            Err(e) => instant_wide(s).map_err(|_| e.0),
        };
    }
    instant_wide(s)
}

/// The wide reading of [`instant_input`]: a year of four to six digits, ` BC`, the whole range.
fn instant_wide(s: &str) -> Result<i128, String> {
    let (body, bc) = match s.strip_suffix(" BC") {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let shape = || format!("it is not {INSTANT_SHAPE}");
    let (Some((date, rest)), true) = (body.split_once('T'), body.is_ascii()) else {
        return Err(shape());
    };
    let mut it = date.splitn(3, '-');
    let (Some(year), Some(mo), Some(d), None) = (it.next(), it.next(), it.next(), it.next()) else {
        return Err(shape());
    };
    if !(4..=6).contains(&year.len()) || mo.len() != 2 || d.len() != 2 {
        return Err(shape());
    }
    if !(all_digits(year) && all_digits(mo) && all_digits(d)) {
        return Err(shape());
    }
    let (Ok(y), Ok(mo), Ok(d)) = (year.parse::<i64>(), mo.parse::<i64>(), d.parse::<i64>()) else {
        return Err(shape());
    };
    if y < 1 {
        return Err(
            "the year must be 0001 or later (write BC after the instant for the years before)"
                .into(),
        );
    }
    let astro = if bc { 1 - y } else { y };
    if !(1..=12).contains(&mo) || d < 1 || d > days_in_month(astro, mo) {
        return Err(format!(
            "{}-{mo:02}-{d:02}{} is not a real calendar date",
            year_text(astro),
            era(astro)
        ));
    }
    // The time of day and the offset are D72's: read them on a day of the old range, then move
    // the result to the day written.
    let probe = Instant::parse(&format!("2000-01-01T{rest}")).map_err(|e| e.0)?;
    let delta = i128::from(probe.micros()) - i128::from(days_from_civil(2000, 1, 1)) * US_PER_DAY;
    let micros = i128::from(days_from_civil(astro, mo, d)) * US_PER_DAY + delta;
    if !(min_micros()..=max_micros()).contains(&micros) {
        return Err(
            "it is outside PostgreSQL's range of instants once the offset is applied (4714-11-24 BC to 294276-12-31)"
                .into(),
        );
    }
    Ok(micros)
}

// ---- buckets ------------------------------------------------------------------------------

/// The index of the period of `b` that holds the day `days` (since 1970-01-01), a number that
/// grows with time and names the period alone: the day count for a day, the Monday's week number
/// (the week of 1970-01-01, a Thursday, is the week of Monday 1969-12-29) for a week and an ISO
/// week, `year * 12 + month - 1` for a month, `year * 4 + quarter - 1` for a quarter and the year
/// for a year, the year astronomical (1 BC is 0). The two infinities (`days` as a key) stay
/// infinities.
pub fn bucket_of_days(days: i128, b: Bucket) -> i128 {
    if days == POS_INF || days == NEG_INF {
        return days;
    }
    let d = days as i64;
    let (y, m, _) = civil_from_days(d);
    i128::from(match b {
        Bucket::Day => d,
        Bucket::Week | Bucket::IsoWeek => (d + 3).div_euclid(7),
        Bucket::Month => y * 12 + m - 1,
        Bucket::Quarter => y * 4 + (m - 1) / 3,
        Bucket::Year => y,
    })
}

/// The day that starts the period `index` of `b` (the Monday of a week), since 1970-01-01.
fn bucket_start_days(index: i64, b: Bucket) -> i64 {
    match b {
        Bucket::Day => index,
        Bucket::Week | Bucket::IsoWeek => index * 7 - 3,
        Bucket::Month => days_from_civil(index.div_euclid(12), index.rem_euclid(12) + 1, 1),
        Bucket::Quarter => days_from_civil(index.div_euclid(4), index.rem_euclid(4) * 3 + 1, 1),
        Bucket::Year => days_from_civil(index, 1, 1),
    }
}

/// The label of the period `index` of `b`: `2026-04-01` (a day, or the Monday of a week),
/// `2026-W15`, `2026-04`, `2026-Q2` or `2026`, with ` BC` after the year of a period before 1 AD
/// (`0044-03 BC`; the ISO week-year decides it for an ISO week) and `infinity` or `-infinity` for
/// the two infinities. A year beyond 9999 has all its digits. In the years 0001 to 9999 it is the
/// label of [`crate::datetime::bucket_label`].
pub fn bucket_label(index: i128, b: Bucket) -> String {
    match index {
        POS_INF => return "infinity".into(),
        NEG_INF => return "-infinity".into(),
        _ => {}
    }
    let start = bucket_start_days(index as i64, b);
    let (y, m, d) = civil_from_days(start);
    match b {
        Bucket::Day | Bucket::Week => format!("{}-{m:02}-{d:02}{}", year_text(y), era(y)),
        Bucket::Month => format!("{}-{m:02}{}", year_text(y), era(y)),
        Bucket::Quarter => format!("{}-Q{}{}", year_text(y), (m - 1) / 3 + 1, era(y)),
        Bucket::Year => format!("{}{}", year_text(y), era(y)),
        Bucket::IsoWeek => {
            // The week belongs to the year of its Thursday.
            let thursday = start + 3;
            let (ty, _, _) = civil_from_days(thursday);
            let week = (thursday - days_from_civil(ty, 1, 1)) / 7 + 1;
            format!("{}-W{week:02}{}", year_text(ty), era(ty))
        }
    }
}

/// The index of the period that a label names, the inverse of [`bucket_label`]: the label of a
/// period that exists (a Monday for a week, a week that the year has, and so on), `infinity` or
/// `-infinity`. `None` for anything else.
pub fn bucket_parse(label: &str, b: Bucket) -> Option<i128> {
    match label {
        "infinity" => return Some(POS_INF),
        "-infinity" => return Some(NEG_INF),
        _ => {}
    }
    let (body, bc) = match label.strip_suffix(" BC") {
        Some(r) => (r, true),
        None => (label, false),
    };
    let year_of = |t: &str| -> Option<i64> {
        if !all_digits(t) || !(4..=7).contains(&t.len()) {
            return None;
        }
        let y: i64 = t.parse().ok()?;
        (y >= 1).then_some(if bc { 1 - y } else { y })
    };
    let two = |t: &str| -> Option<i64> {
        (t.len() == 2 && all_digits(t))
            .then(|| t.parse().ok())
            .flatten()
    };
    let index = match b {
        Bucket::Day | Bucket::Week => {
            let mut it = body.splitn(3, '-');
            let (y, m, d) = (year_of(it.next()?)?, two(it.next()?)?, two(it.next()?)?);
            if !(1..=12).contains(&m) || !(1..=days_in_month(y, m)).contains(&d) {
                return None;
            }
            let days = days_from_civil(y, m, d);
            match b {
                Bucket::Week if weekday(days) != 0 => return None,
                Bucket::Week => (days + 3).div_euclid(7),
                _ => days,
            }
        }
        Bucket::Month => {
            let (y, m) = body.split_once('-')?;
            let (y, m) = (year_of(y)?, two(m)?);
            if !(1..=12).contains(&m) {
                return None;
            }
            y * 12 + m - 1
        }
        Bucket::Quarter => {
            let (y, q) = body.split_once("-Q")?;
            let y = year_of(y)?;
            let q = match q.as_bytes() {
                [c @ b'1'..=b'4'] => i64::from(c - b'0'),
                _ => return None,
            };
            y * 4 + q - 1
        }
        Bucket::Year => year_of(body)?,
        Bucket::IsoWeek => {
            let (y, w) = body.split_once("-W")?;
            let (y, w) = (year_of(y)?, two(w)?);
            if !(1..=53).contains(&w) {
                return None;
            }
            let jan4 = days_from_civil(y, 1, 4);
            let monday = jan4 - weekday(jan4) + (w - 1) * 7;
            (monday + 3).div_euclid(7)
        }
    };
    let index = i128::from(index);
    // A label that names no period (week 53 of a year of 52 weeks) is none.
    (bucket_label(index, b) == label).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_forms_of_the_years_0001_to_9999_are_d72s() {
        assert_eq!(date_key("1970-01-01"), Some(0));
        assert_eq!(
            date_key("2026-03-29").map(date_text).as_deref(),
            Some("2026-03-29")
        );
        assert_eq!(instant_key("1970-01-01T00:00:00.000000Z"), Some(0));
        assert_eq!(
            instant_key("2026-03-29T01:30:00.000000Z")
                .map(instant_text)
                .as_deref(),
            Some("2026-03-29T01:30:00.000000Z")
        );
        for bad in [
            "2026-02-30",
            "2026-3-29",
            "26-03-29",
            "2026-03-29 ",
            "2026-13-01",
            "2025-02-29",
        ] {
            assert_eq!(date_key(bad), None, "{bad}");
        }
        assert_eq!(
            date_key("2024-02-29").map(date_text).as_deref(),
            Some("2024-02-29")
        );
        for bad in [
            "2026-03-29T01:30:00Z",
            "2026-03-29T24:00:00.000000Z",
            "2026-03-29T01:60:00.000000Z",
            "2026-03-29T01:30:00.000000+00:00",
            "2026-03-29t01:30:00.000000Z",
        ] {
            assert_eq!(instant_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_ends_of_postgresqls_ranges_and_what_is_beyond() {
        assert!(date_key("5874897-12-31").is_some());
        assert_eq!(date_key("5874898-01-01"), None);
        assert!(date_key("4714-11-24 BC").is_some());
        assert_eq!(date_key("4714-11-23 BC"), None);
        assert!(instant_key("294276-12-31T23:59:59.999999Z").is_some());
        assert_eq!(instant_key("294277-01-01T00:00:00.000000Z"), None);
        assert!(instant_key("4714-11-24T00:00:00.000000Z BC").is_some());
        assert_eq!(instant_key("4714-11-23T23:59:59.999999Z BC"), None);
        // A date past the last instant is a date and not an instant.
        assert_eq!(instant_key("5874897-12-31T00:00:00.000000Z"), None);
        // There is no year 0, and the era needs its form.
        assert_eq!(date_key("0000-01-01"), None);
        assert_eq!(date_key("0000-01-01 BC"), None);
        assert_eq!(date_key("0044-03-15 bc"), None);
        assert_eq!(date_key("044-03-15"), None);
    }

    #[test]
    fn order_is_by_value_and_the_special_values_bound_it() {
        let dates = [
            "-infinity",
            "4714-11-24 BC",
            "0044-03-15 BC",
            "0001-01-01 BC",
            "0001-01-01",
            "9999-12-31",
            "10000-01-01",
            "5874897-12-31",
            "infinity",
        ];
        let keys: Vec<i128> = dates.iter().map(|d| date_key(d).unwrap()).collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
        for (d, k) in dates.iter().zip(&keys) {
            assert_eq!(date_text(*k), *d);
        }
        // The text order is not the value order past the years 0001 to 9999.
        assert!("10000-01-01" < "9999-12-31");
        let instants = [
            "-infinity",
            "4714-11-24T00:00:00.000000Z BC",
            "0044-03-15T10:00:00.000000Z BC",
            "0001-01-01T00:00:00.000000Z",
            "9999-12-31T23:59:59.999999Z",
            "10000-01-01T00:00:00.000000Z",
            "294276-12-31T23:59:59.999999Z",
            "infinity",
        ];
        let keys: Vec<i128> = instants.iter().map(|d| instant_key(d).unwrap()).collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
        for (d, k) in instants.iter().zip(&keys) {
            assert_eq!(instant_text(*k), *d);
        }
    }

    #[test]
    fn the_last_instant_does_not_fit_64_bits() {
        let k = instant_key("294276-12-31T23:59:59.999999Z").unwrap();
        assert!(k > i128::from(i64::MAX));
    }

    #[test]
    fn input_forms_extend_the_plain_ones_and_keep_their_meaning() {
        // The special values in any case, as PostgreSQL reads them.
        for t in ["infinity", "Infinity", "INFINITY", "+infinity"] {
            assert_eq!(date_input(t), Ok(POS_INF), "{t}");
            assert_eq!(instant_input(t), Ok(POS_INF), "{t}");
        }
        for t in ["-infinity", "-Infinity"] {
            assert_eq!(date_input(t), Ok(NEG_INF), "{t}");
            assert_eq!(instant_input(t), Ok(NEG_INF), "{t}");
        }
        // The years 0001 to 9999 mean what D72 says, offsets included.
        assert_eq!(
            instant_input("2026-03-29T03:30:00+02:00"),
            Ok(instant_key("2026-03-29T01:30:00.000000Z").unwrap())
        );
        assert!(instant_input("2026-03-29T01:30:00").is_err());
        assert!(instant_input("2026-03-29t01:30:00Z").is_err());
        // Beyond them, the same rules for the time and the offset.
        assert_eq!(
            instant_input("200000-07-01T14:00:00+02:00"),
            Ok(instant_key("200000-07-01T12:00:00.000000Z").unwrap())
        );
        assert_eq!(
            instant_input("0044-03-15T11:00:00+01:00 BC"),
            Ok(instant_key("0044-03-15T10:00:00.000000Z BC").unwrap())
        );
        assert!(instant_input("294276-12-31T23:59:59.999999Z").is_ok());
        let e = instant_input("294276-12-31T23:59:59.999999-01:00").unwrap_err();
        assert!(e.contains("outside PostgreSQL's range"), "{e}");
        let e = instant_input("4714-11-24T00:00:00+01:00 BC").unwrap_err();
        assert!(e.contains("outside PostgreSQL's range"), "{e}");
        // A four-digit year that the offset moves past year 9999 or before year 1 AD is read on
        // the wide path, as PostgreSQL reads it (`10000-01-01 04:00:00+00`, `0001-12-31 23:00:00+00 BC`).
        assert_eq!(
            instant_input("9999-12-31T23:00:00-05:00"),
            Ok(instant_key("10000-01-01T04:00:00.000000Z").unwrap())
        );
        assert_eq!(
            instant_input("0001-01-01T00:00:00+01:00"),
            Ok(instant_key("0001-12-31T23:00:00.000000Z BC").unwrap())
        );
        // The words of D72 stay for what is wrong in a four-digit year.
        assert!(instant_input("2026-13-01T00:00:00Z").is_err());
        assert!(instant_input("2026-03-29T25:00:00Z").is_err());
        assert!(instant_input("10000-02-30T00:00:00Z").is_err());
        assert!(instant_input("0000-01-01T00:00:00Z BC").is_err());
        assert!(instant_input("1234567-01-01T00:00:00Z").is_err());
        assert!(date_input("10000-01-01").is_ok());
        assert!(date_input("5874898-01-01").is_err());
        assert!(date_input("2026-3-1").is_err());
    }

    #[test]
    fn buckets_are_periods_on_the_calendar_and_their_labels_are_chronological_keys() {
        let day = |s: &str| date_key(s).unwrap();
        let label = |s: &str, b: Bucket| bucket_label(bucket_of_days(day(s), b), b);
        assert_eq!(label("2026-04-17", Bucket::Day), "2026-04-17");
        assert_eq!(label("2026-04-17", Bucket::Week), "2026-04-13");
        assert_eq!(label("2026-01-01", Bucket::IsoWeek), "2026-W01");
        assert_eq!(label("2027-01-01", Bucket::IsoWeek), "2026-W53");
        assert_eq!(label("2026-04-17", Bucket::Month), "2026-04");
        assert_eq!(label("2026-04-17", Bucket::Quarter), "2026-Q2");
        assert_eq!(label("2026-04-17", Bucket::Year), "2026");
        // Beyond 9999 and before 1 AD.
        assert_eq!(label("10000-03-01", Bucket::Month), "10000-03");
        assert_eq!(label("10000-03-01", Bucket::IsoWeek), "10000-W09");
        assert_eq!(label("0044-03-15 BC", Bucket::Month), "0044-03 BC");
        assert_eq!(label("0044-03-15 BC", Bucket::IsoWeek), "0044-W11 BC");
        assert_eq!(label("0044-08-15 BC", Bucket::Week), "0044-08-12 BC");
        assert_eq!(label("0001-01-01 BC", Bucket::Year), "0001 BC");
        assert_eq!(label("0001-01-01", Bucket::Year), "0001");
        // The period of the first day exists although its own first day does not.
        assert_eq!(label("4714-11-24 BC", Bucket::Month), "4714-11 BC");
        // The infinities stay infinities.
        assert_eq!(
            bucket_label(bucket_of_days(POS_INF, Bucket::Month), Bucket::Month),
            "infinity"
        );
        assert_eq!(
            bucket_label(bucket_of_days(NEG_INF, Bucket::Year), Bucket::Year),
            "-infinity"
        );
        // The index grows with time, so the keys order as the periods do.
        for unit in [
            Bucket::Day,
            Bucket::Week,
            Bucket::Month,
            Bucket::Quarter,
            Bucket::Year,
        ] {
            let ds = [
                "-infinity",
                "4714-11-24 BC",
                "0044-03-15 BC",
                "0001-01-01",
                "9999-12-31",
                "10000-01-01",
                "5874897-12-31",
                "infinity",
            ];
            let ix: Vec<i128> = ds.iter().map(|d| bucket_of_days(day(d), unit)).collect();
            // A period holds many days: two of the dates may share one (a Friday and the Saturday
            // after it are one week), but the index never goes back.
            assert!(ix.windows(2).all(|w| w[0] <= w[1]), "{unit:?} {ix:?}");
        }
    }

    #[test]
    fn a_label_parses_back_to_its_period_and_only_a_real_one_does() {
        for unit in [
            Bucket::Day,
            Bucket::Week,
            Bucket::IsoWeek,
            Bucket::Month,
            Bucket::Quarter,
            Bucket::Year,
        ] {
            for d in [
                "4714-11-24 BC",
                "0044-03-15 BC",
                "0001-01-01 BC",
                "0001-01-01",
                "2024-02-29",
                "2026-12-31",
                "9999-12-31",
                "10000-01-01",
                "200000-07-01",
                "5874897-12-31",
            ] {
                let ix = bucket_of_days(date_key(d).unwrap(), unit);
                let l = bucket_label(ix, unit);
                assert_eq!(bucket_parse(&l, unit), Some(ix), "{unit:?} {d} {l}");
            }
            assert_eq!(bucket_parse("infinity", unit), Some(POS_INF));
            assert_eq!(bucket_parse("-infinity", unit), Some(NEG_INF));
        }
        // 2026 has 53 ISO weeks, 2025 has 52.
        assert!(bucket_parse("2026-W53", Bucket::IsoWeek).is_some());
        assert_eq!(bucket_parse("2025-W53", Bucket::IsoWeek), None);
        assert_eq!(
            bucket_parse("2026-04-14", Bucket::Week),
            None,
            "not a Monday"
        );
        assert_eq!(bucket_parse("2026-02-30", Bucket::Day), None);
        assert_eq!(bucket_parse("2026-Q5", Bucket::Quarter), None);
        assert_eq!(bucket_parse("2026-13", Bucket::Month), None);
        assert_eq!(bucket_parse("26", Bucket::Year), None);
        assert_eq!(bucket_parse("0000", Bucket::Year), None);
    }
}
