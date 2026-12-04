//! The dates and instants of a typed model as PostgreSQL stores them (D104 Decision 2 and 3,
//! amended 2026-12-02, OR-47): a `date` from 4714-11-24 BC to 5874897-12-31 AD, a `timestamptz`
//! from 4714-11-24 BC to 294276-12-31T23:59:59.999999 AD, and `infinity` and `-infinity` in both.
//!
//! The text of a value is PostgreSQL's own under `DateStyle` ISO: `YYYY-MM-DD`, the year padded to
//! four digits and written in full when longer, ` BC` after a year before 1 AD (`0044-03-15 BC`;
//! year 1 BC is the year before 1 AD, there is no year 0), and an instant as its time in UTC in the
//! canonical form of D72 (`2026-03-29T01:30:00.000000Z`) with the same year and era rules. In the
//! years 0001 to 9999 the text is exactly what D72 writes.
//!
//! A value has one order key, a 128-bit count (days since 1970-01-01 for a date, microseconds since
//! 1970 for an instant), with `-infinity` below and `infinity` above every value. The in-memory
//! paths of a typed model compare and order by this key, never by the text. An instant needs more
//! than 64 bits of microseconds (PostgreSQL's last instant is about 29 years past the end of an
//! `i64` count from 1970), which is why the key is 128 bits.

/// The order key of `-infinity`.
pub const NEG_INF: i128 = i128::MIN;
/// The order key of `infinity`.
pub const POS_INF: i128 = i128::MAX;

const US_PER_DAY: i128 = 86_400_000_000;

/// Days since 1970-01-01 of a proleptic Gregorian date; `year` is astronomical (1 BC is 0).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn is_leap(year: i64) -> bool {
    year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
    }
}

/// The civil date of a count of days since 1970-01-01, with an astronomical year.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// PostgreSQL's first date, 4714-11-24 BC, and its last, 5874897-12-31 AD, as days since 1970.
fn min_days() -> i64 {
    days_from_civil(-4713, 11, 24)
}
fn max_days() -> i64 {
    days_from_civil(5_874_897, 12, 31)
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

/// `YYYY-MM-DD` (or ` BC`) of a count of days since 1970.
fn civil_text(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    if y >= 1 {
        format!("{y:04}-{m:02}-{d:02}")
    } else {
        format!("{:04}-{m:02}-{d:02} BC", 1 - y)
    }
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

fn min_micros() -> i128 {
    i128::from(min_days()) * US_PER_DAY
}
fn max_micros() -> i128 {
    i128::from(days_from_civil(294_276, 12, 31)) * US_PER_DAY + US_PER_DAY - 1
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
    let era = if y >= 1 { String::new() } else { " BC".into() };
    let year = if y >= 1 { y } else { 1 - y };
    format!("{year:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{us:06}Z{era}")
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
}
