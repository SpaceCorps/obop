//! Numbers held exactly. Money and quantities are whole units of the last decimal, and a JSON
//! number is read through its shortest form, which is exact up to [`LIMIT`].

use serde_json::Number;

/// Beyond this many units a JSON number may not be the number that was written.
const LIMIT: i128 = 999_999_999_999_999;

/// `number` in units of its `decimals`-th decimal: 12.5 at two decimals is 1250. None when it
/// has more decimals or is too large.
pub fn read_decimal(number: &Number, decimals: u8) -> Option<i64> {
    let text = number.to_string();
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (text.as_str(), 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let fraction = fraction.trim_end_matches('0');
    let digits: i128 = format!("{whole}{fraction}").parse().ok()?;
    let power = exponent
        .checked_add(i32::from(decimals))?
        .checked_sub(i32::try_from(fraction.len()).ok()?)?;
    let factor = 10_i128.checked_pow(power.unsigned_abs())?;
    let units = if power >= 0 {
        digits.checked_mul(factor)?
    } else if digits % factor == 0 {
        digits / factor
    } else {
        return None;
    };
    if units.abs() > LIMIT {
        return None;
    }
    i64::try_from(units).ok()
}

/// The JSON number for `units` of the `decimals`-th decimal: a whole number when it is one.
pub fn decimal_number(units: i64, decimals: u8) -> Option<Number> {
    let scale = 10_u64.checked_pow(u32::from(decimals))?;
    if i128::from(units).abs() > LIMIT {
        return None;
    }
    let sign = if units < 0 { "-" } else { "" };
    let whole = units.unsigned_abs() / scale;
    let fraction = units.unsigned_abs() % scale;
    let text = if fraction == 0 {
        format!("{sign}{whole}")
    } else {
        format!(
            "{sign}{whole}.{fraction:0width$}",
            width = usize::from(decimals)
        )
    };
    serde_json::from_str(&text).ok()
}
