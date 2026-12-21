//! PostgreSQL's `numeric` as a value (D104 Decision 2, the kind `numeric`), and the other
//! column forms that every backend must hold exactly as PostgreSQL does: `uuid`.
//!
//! [`Num`] keeps each value's own scale (`1.50` stays `1.50`), accepts every form that PostgreSQL's
//! `numeric` input accepts (a sign, surrounding white space, an exponent, `_` between digits,
//! `0x`, `0o` and `0b` integers, `NaN`, `Infinity` and `-Infinity`), prints as PostgreSQL prints
//! it, compares as PostgreSQL compares it, and rounds to `numeric(p, s)` half away from zero. The
//! tests of `typed_pg_tests` pin every one of these against a PostgreSQL server.

use std::cmp::Ordering;

/// PostgreSQL's limits for the digits of a `numeric` value.
pub const MAX_INT_DIGITS: usize = 131_072;
pub const MAX_SCALE: usize = 16_383;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Class {
    Finite,
    NaN,
    PosInf,
    NegInf,
}

/// A `numeric` value: sign, digits and its own display scale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Num {
    class: Class,
    neg: bool,
    /// ASCII digits of the integer part without leading zeros (`"0"` for none).
    int: String,
    /// ASCII digits after the point; its length is the scale (trailing zeros are kept).
    frac: String,
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
}

fn strip_zeros(s: &str) -> String {
    let t = s.trim_start_matches('0');
    if t.is_empty() {
        "0".to_string()
    } else {
        t.to_string()
    }
}

/// Digits with single `_` between digits (and, as PostgreSQL does, nowhere else) as plain digits;
/// `None` for anything else. `radix` selects the digit set.
fn digits_with_underscores(s: &str, radix: u32) -> Option<String> {
    let mut out = String::new();
    let mut prev_digit = false;
    let mut pending_underscore = false;
    for c in s.chars() {
        if c == '_' {
            if !prev_digit || pending_underscore {
                return None;
            }
            pending_underscore = true;
            continue;
        }
        if !c.is_digit(radix) {
            return None;
        }
        out.push(c);
        prev_digit = true;
        pending_underscore = false;
    }
    if pending_underscore || out.is_empty() {
        return None;
    }
    Some(out)
}

/// The decimal digits of the integer written in `radix` digits.
fn to_decimal(digits: &str, radix: u32) -> String {
    // Little-endian base 10 digits.
    let mut dec: Vec<u32> = vec![0];
    for c in digits.chars() {
        let mut carry = c.to_digit(radix).unwrap_or(0);
        for d in dec.iter_mut() {
            let v = *d * radix + carry;
            *d = v % 10;
            carry = v / 10;
        }
        while carry > 0 {
            dec.push(carry % 10);
            carry /= 10;
        }
    }
    let s: String = dec
        .iter()
        .rev()
        .map(|d| char::from_digit(*d, 10).unwrap_or('0'))
        .collect();
    strip_zeros(&s)
}

impl Num {
    fn special(class: Class) -> Num {
        Num {
            class,
            neg: false,
            int: "0".into(),
            frac: String::new(),
        }
    }

    /// Parse as `numeric_in` does. `None` for text it does not accept (or a value beyond its limits).
    pub fn parse(text: &str) -> Option<Num> {
        let t = text.trim_matches(is_space);
        if t.is_empty() {
            return None;
        }
        let lower = t.to_ascii_lowercase();
        match lower.as_str() {
            "nan" => return Some(Num::special(Class::NaN)),
            "infinity" | "+infinity" | "inf" | "+inf" => return Some(Num::special(Class::PosInf)),
            "-infinity" | "-inf" => return Some(Num::special(Class::NegInf)),
            _ => {}
        }
        let (neg, body) = match t.as_bytes()[0] {
            b'-' => (true, &t[1..]),
            b'+' => (false, &t[1..]),
            _ => (false, t),
        };
        if body.is_empty() {
            return None;
        }
        // 0x, 0o and 0b integers.
        let lb = body.to_ascii_lowercase();
        for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
            if let Some(rest) = lb.strip_prefix(prefix) {
                // One `_` may follow the prefix (`0x_1F`), as PostgreSQL accepts.
                let rest = rest.strip_prefix('_').unwrap_or(rest);
                let digits = digits_with_underscores(rest, radix)?;
                let int = to_decimal(&digits, radix);
                return Num::finite(neg, int, String::new());
            }
        }
        // Decimal: digits [. digits] [e [sign] digits], with `_` between digits.
        let (mantissa, exponent) = match lb.find('e') {
            Some(i) => (&lb[..i], Some(&lb[i + 1..])),
            None => (lb.as_str(), None),
        };
        let (ip, fp) = match mantissa.find('.') {
            Some(i) => (&mantissa[..i], Some(&mantissa[i + 1..])),
            None => (mantissa, None),
        };
        if ip.is_empty() && fp.is_none_or(str::is_empty) {
            return None;
        }
        let int_digits = if ip.is_empty() {
            String::new()
        } else {
            digits_with_underscores(ip, 10)?
        };
        let frac_digits = match fp {
            None => String::new(),
            Some("") => String::new(),
            Some(f) => digits_with_underscores(f, 10)?,
        };
        let exp: i64 = match exponent {
            None => 0,
            Some(e) => {
                let (eneg, edigits) = match e.as_bytes().first() {
                    Some(b'-') => (true, &e[1..]),
                    Some(b'+') => (false, &e[1..]),
                    _ => (false, e),
                };
                let d = digits_with_underscores(edigits, 10)?;
                // PostgreSQL reads an exponent up to 1073741823; one that moves a value past its
                // digits is refused below, a zero is zero whatever the exponent.
                let v: i64 = d.parse().ok().filter(|v| *v <= 1_073_741_823)?;
                if eneg { -v } else { v }
            }
        };
        // Shift the point by the exponent.
        let all = format!("{int_digits}{frac_digits}");
        if exp >= 0 && all.bytes().all(|b| b == b'0') {
            // A zero keeps the scale its digits give less the exponent (`0.000e2` prints `0.0`).
            let dscale = frac_digits.len().saturating_sub(exp as usize);
            return Num::finite(neg, "0".to_string(), "0".repeat(dscale));
        }
        let point = int_digits.len() as i64 + exp;
        let (int, frac) = if point <= 0 {
            let zeros = usize::try_from(-point).ok()?;
            if zeros > MAX_SCALE + all.len() {
                return None;
            }
            ("0".to_string(), format!("{}{all}", "0".repeat(zeros)))
        } else if point as usize >= all.len() {
            let zeros = point as usize - all.len();
            if zeros > MAX_INT_DIGITS {
                return None;
            }
            (format!("{all}{}", "0".repeat(zeros)), String::new())
        } else {
            (
                all[..point as usize].to_string(),
                all[point as usize..].to_string(),
            )
        };
        // The display scale: the fraction digits of the mantissa less the exponent, at least 0.
        let dscale = (frac_digits.len() as i64 - exp).max(0) as usize;
        let mut frac = frac;
        if frac.len() > dscale {
            // Only zeros can be cut: they came from the exponent shifting digits across the point.
            frac.truncate(dscale);
        } else {
            while frac.len() < dscale {
                frac.push('0');
            }
        }
        Num::finite(neg, strip_zeros(&int), frac)
    }

    fn finite(neg: bool, int: String, frac: String) -> Option<Num> {
        let int = strip_zeros(&int);
        if (int != "0" && int.len() > MAX_INT_DIGITS) || frac.len() > MAX_SCALE {
            return None;
        }
        let zero = int == "0" && frac.bytes().all(|b| b == b'0');
        Some(Num {
            class: Class::Finite,
            neg: neg && !zero,
            int,
            frac,
        })
    }

    pub fn is_finite(&self) -> bool {
        self.class == Class::Finite
    }

    /// The text PostgreSQL prints.
    pub fn print(&self) -> String {
        match self.class {
            Class::NaN => "NaN".into(),
            Class::PosInf => "Infinity".into(),
            Class::NegInf => "-Infinity".into(),
            Class::Finite => {
                let sign = if self.neg { "-" } else { "" };
                if self.frac.is_empty() {
                    format!("{sign}{}", self.int)
                } else {
                    format!("{sign}{}.{}", self.int, self.frac)
                }
            }
        }
    }

    /// The same value rounded to `scale` fractional digits, half away from zero, as `numeric(p, s)`
    /// input does; `None` when it has more than `precision - scale` integer digits then
    /// (PostgreSQL's "numeric field overflow") or is not finite.
    pub fn fit(&self, precision: usize, scale: usize) -> Option<Num> {
        if !self.is_finite() {
            return None;
        }
        let mut int = self.int.clone();
        let mut frac = self.frac.clone();
        if frac.len() > scale {
            let round_up = frac.as_bytes()[scale] >= b'5';
            frac.truncate(scale);
            if round_up {
                let mut digits: Vec<u8> = format!("{int}{frac}").into_bytes();
                let mut i = digits.len();
                loop {
                    if i == 0 {
                        digits.insert(0, b'1');
                        break;
                    }
                    i -= 1;
                    if digits[i] == b'9' {
                        digits[i] = b'0';
                    } else {
                        digits[i] += 1;
                        break;
                    }
                }
                let s = String::from_utf8(digits).unwrap_or_default();
                let cut = s.len() - scale;
                int = s[..cut].to_string();
                frac = s[cut..].to_string();
            }
        }
        while frac.len() < scale {
            frac.push('0');
        }
        let int = strip_zeros(&int);
        if int != "0" && int.len() + scale > precision {
            return None;
        }
        if int == "0" && scale > precision {
            return None;
        }
        Num::finite(self.neg, int, frac)
    }

    /// PostgreSQL's order: `NaN` equals itself and sorts above everything, `Infinity` above every
    /// number, and numbers compare by value whatever their scale.
    pub fn compare(&self, o: &Num) -> Ordering {
        let rank = |n: &Num| match n.class {
            Class::NegInf => 0,
            Class::Finite => 1,
            Class::PosInf => 2,
            Class::NaN => 3,
        };
        match rank(self).cmp(&rank(o)) {
            Ordering::Equal if self.class == Class::Finite => {}
            other => return other,
        }
        let zero = |n: &Num| n.int == "0" && n.frac.bytes().all(|b| b == b'0');
        let sign = |n: &Num| {
            if zero(n) {
                0
            } else if n.neg {
                -1
            } else {
                1
            }
        };
        match sign(self).cmp(&sign(o)) {
            Ordering::Equal => {}
            other => return other,
        }
        let mag = self
            .int
            .len()
            .cmp(&o.int.len())
            .then_with(|| self.int.cmp(&o.int))
            .then_with(|| {
                let n = self.frac.len().max(o.frac.len());
                let pad = |s: &str| format!("{s:0<n$}");
                pad(&self.frac).cmp(&pad(&o.frac))
            });
        if self.neg { mag.reverse() } else { mag }
    }

    /// `self + other`, `self - other` and `self * other` of two finite values, with PostgreSQL's
    /// result scale (the larger scale for a sum, the sum of the scales for a product).
    pub fn add(&self, o: &Num, subtract: bool) -> Option<Num> {
        if !self.is_finite() || !o.is_finite() {
            return None;
        }
        let scale = self.frac.len().max(o.frac.len());
        let a = self.scaled(scale);
        let b = o.scaled(scale);
        let b_neg = o.neg != subtract;
        let (neg, mag) = if self.neg == b_neg {
            (self.neg, add_mag(&a, &b))
        } else {
            match cmp_mag(&a, &b) {
                Ordering::Equal => (false, "0".to_string()),
                Ordering::Greater => (self.neg, sub_mag(&a, &b)),
                Ordering::Less => (b_neg, sub_mag(&b, &a)),
            }
        };
        Num::from_scaled(neg, &mag, scale)
    }

    pub fn mul(&self, o: &Num) -> Option<Num> {
        if !self.is_finite() || !o.is_finite() {
            return None;
        }
        let (a, b) = (self.scaled(self.frac.len()), o.scaled(o.frac.len()));
        let mut prod = vec![0u32; a.len() + b.len()];
        for (i, x) in a.bytes().rev().enumerate() {
            for (j, y) in b.bytes().rev().enumerate() {
                prod[i + j] += u32::from(x - b'0') * u32::from(y - b'0');
            }
        }
        let mut carry = 0;
        for p in prod.iter_mut() {
            let v = *p + carry;
            *p = v % 10;
            carry = v / 10;
        }
        let digits: String = prod
            .iter()
            .rev()
            .map(|d| char::from_digit(*d, 10).unwrap_or('0'))
            .collect();
        Num::from_scaled(
            self.neg != o.neg,
            &strip_zeros(&digits),
            self.frac.len() + o.frac.len(),
        )
    }

    /// The digits of the value without the point, at `scale` fractional digits (no sign).
    fn scaled(&self, scale: usize) -> String {
        let mut s = format!("{}{}", self.int, self.frac);
        s.push_str(&"0".repeat(scale - self.frac.len()));
        strip_zeros(&s)
    }

    fn from_scaled(neg: bool, digits: &str, scale: usize) -> Option<Num> {
        let padded = format!("{digits:0>w$}", w = scale + 1);
        let cut = padded.len() - scale;
        Num::finite(neg, padded[..cut].to_string(), padded[cut..].to_string())
    }

    /// `abs(x)`.
    pub fn abs(&self) -> Num {
        let mut n = self.clone();
        n.neg = false;
        if n.class == Class::NegInf {
            n.class = Class::PosInf;
        }
        n
    }

    /// `round(x, s)`: half away from zero, at scale `s` (`s` may be negative).
    pub fn round(&self, s: i32) -> Option<Num> {
        if !self.is_finite() {
            return Some(self.clone());
        }
        if s >= 0 {
            return self.fit(usize::MAX / 2, s as usize);
        }
        let shift = (-s) as usize;
        let int = &self.int;
        if int.len() <= shift {
            let up = int.len() == shift && int.as_bytes()[0] >= b'5';
            return Num::finite(
                self.neg,
                if up {
                    format!("1{}", "0".repeat(shift))
                } else {
                    "0".into()
                },
                String::new(),
            );
        }
        let cut = int.len() - shift;
        let up = int.as_bytes()[cut] >= b'5';
        let head = Num::parse(&int[..cut])?;
        let head = if up {
            head.add(&Num::parse("1")?, false)?
        } else {
            head
        };
        Num::finite(
            self.neg,
            format!("{}{}", head.int, "0".repeat(shift)),
            String::new(),
        )
    }
}

fn cmp_mag(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn add_mag(a: &str, b: &str) -> String {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let n = a.len().max(b.len());
    let mut out = Vec::with_capacity(n + 1);
    let mut carry = 0;
    for i in 0..n {
        let x = if i < a.len() {
            a[a.len() - 1 - i] - b'0'
        } else {
            0
        };
        let y = if i < b.len() {
            b[b.len() - 1 - i] - b'0'
        } else {
            0
        };
        let v = x + y + carry;
        out.push(b'0' + v % 10);
        carry = v / 10;
    }
    if carry > 0 {
        out.push(b'0' + carry);
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// `a - b` for `a >= b`.
fn sub_mag(a: &str, b: &str) -> String {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i16;
    for i in 0..a.len() {
        let x = i16::from(a[a.len() - 1 - i] - b'0');
        let y = if i < b.len() {
            i16::from(b[b.len() - 1 - i] - b'0')
        } else {
            0
        };
        let mut v = x - y - borrow;
        if v < 0 {
            v += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(b'0' + v as u8);
    }
    out.reverse();
    strip_zeros(&String::from_utf8(out).unwrap_or_default())
}

/// A `uuid` as PostgreSQL's input accepts it, printed as PostgreSQL prints it (36 lower-case
/// characters with hyphens). Accepted: 32 hex digits with or without hyphens after any group of
/// four digits, optionally in braces. `None` for anything else.
pub fn uuid_canonical(text: &str) -> Option<String> {
    let mut s = text;
    let braced = s.starts_with('{');
    if braced {
        s = s.strip_prefix('{')?.strip_suffix('}')?;
    }
    let mut hex = String::with_capacity(32);
    let mut count = 0;
    let mut chars = s.chars().peekable();
    let mut after_hyphen = false;
    while let Some(c) = chars.next() {
        if c == '-' {
            // A hyphen only after a group of four digits (never two in a row), and not at the
            // start or the end.
            if after_hyphen || count == 0 || count % 4 != 0 || count == 32 || chars.peek().is_none()
            {
                return None;
            }
            after_hyphen = true;
            continue;
        }
        after_hyphen = false;
        if !c.is_ascii_hexdigit() {
            return None;
        }
        hex.push(c.to_ascii_lowercase());
        count += 1;
    }
    if hex.len() != 32 {
        return None;
    }
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> String {
        Num::parse(s).map_or_else(|| "ERR".to_string(), |n| n.print())
    }

    #[test]
    fn the_forms_of_numeric_input() {
        for (i, o) in [
            ("1.50", "1.50"),
            ("1.50e1", "15.0"),
            ("1e2", "100"),
            ("-0.0", "0.0"),
            (" 007.10 ", "7.10"),
            ("+5", "5"),
            (".5", "0.5"),
            ("5.", "5"),
            ("1_000.5", "1000.5"),
            ("0x1F", "31"),
            ("0b101", "5"),
            ("0x_1F", "31"),
            ("0o_7", "7"),
            ("0x__1", "ERR"),
            ("1e1_0", "10000000000"),
            ("0o17", "15"),
            ("NaN", "NaN"),
            ("inf", "Infinity"),
            ("-Infinity", "-Infinity"),
            ("1e-3", "0.001"),
            ("12.5e-1", "1.25"),
            ("", "ERR"),
            (".", "ERR"),
            ("1__0", "ERR"),
            ("_1", "ERR"),
            ("1_", "ERR"),
            ("1e", "ERR"),
            ("abc", "ERR"),
            ("1.2.3", "ERR"),
        ] {
            assert_eq!(p(i), o, "{i:?}");
        }
    }

    #[test]
    fn rounding_to_precision_and_scale() {
        let f = |s: &str, pr, sc| Num::parse(s).and_then(|n| n.fit(pr, sc)).map(|n| n.print());
        assert_eq!(f("1.005", 10, 2).as_deref(), Some("1.01"));
        assert_eq!(f("-1.005", 10, 2).as_deref(), Some("-1.01"));
        assert_eq!(f("0.994", 10, 2).as_deref(), Some("0.99"));
        assert_eq!(f("999.995", 5, 2).as_deref(), None);
        assert_eq!(f("99.995", 4, 2).as_deref(), None);
        assert_eq!(f("-0.001", 5, 2).as_deref(), Some("0.00"));
        assert_eq!(f("5", 5, 2).as_deref(), Some("5.00"));
        assert_eq!(f("0.995", 2, 2).as_deref(), None);
    }

    #[test]
    fn the_order_of_numeric() {
        let c = |a: &str, b: &str| Num::parse(a).unwrap().compare(&Num::parse(b).unwrap());
        assert_eq!(c("1.50", "1.5"), Ordering::Equal);
        assert_eq!(c("NaN", "NaN"), Ordering::Equal);
        assert_eq!(c("NaN", "Infinity"), Ordering::Greater);
        assert_eq!(c("-2", "-1"), Ordering::Less);
        assert_eq!(c("10", "9.99"), Ordering::Greater);
        assert_eq!(c("-Infinity", "-1e10"), Ordering::Less);
    }

    #[test]
    fn arithmetic_keeps_the_scales_of_postgresql() {
        let n = |s: &str| Num::parse(s).unwrap();
        assert_eq!(n("1.5").add(&n("2.25"), false).unwrap().print(), "3.75");
        assert_eq!(n("1.5").add(&n("2.25"), true).unwrap().print(), "-0.75");
        assert_eq!(n("1.50").mul(&n("2.5")).unwrap().print(), "3.750");
        assert_eq!(n("-1.5").mul(&n("0")).unwrap().print(), "0.0");
        assert_eq!(n("2.345").round(2).unwrap().print(), "2.35");
        assert_eq!(n("1250").round(-2).unwrap().print(), "1300");
    }

    #[test]
    fn a_zero_is_zero_whatever_the_exponent() {
        // Pinned against PostgreSQL 18 (`select '<text>'::numeric`).
        for (i, o) in [
            ("0e+9995000", Some("0")),
            ("0000e+9992999", Some("0")),
            ("0e+1073741823", Some("0")),
            ("0e+1073741824", None),
            ("0.000e2", Some("0.0")),
            ("0.000e5", Some("0")),
            ("00e1000000", Some("0")),
            ("0.0000e-0", Some("0.0000")),
            ("0e-9995000", None),
            ("0.00e-9995000", None),
            ("0.5e2000000", None),
            ("-0e5", Some("0")),
        ] {
            assert_eq!(Num::parse(i).map(|n| n.print()).as_deref(), o, "{i}");
        }
    }

    #[test]
    fn uuid_forms() {
        for (i, o) in [
            (
                "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11",
                Some("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
            ),
            (
                "a0eebc999c0b4ef8bb6d6bb9bd380a11",
                Some("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
            ),
            (
                "{a0eebc99-9c0b4ef8-bb6d6bb9-bd380a11}",
                Some("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
            ),
            (
                "a0ee-bc99-9c0b-4ef8-bb6d-6bb9-bd38-0a11",
                Some("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
            ),
            ("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a1", None),
            ("-a0eebc999c0b4ef8bb6d6bb9bd380a11", None),
            ("a0eebc999c0b4ef8bb6d6bb9bd380a11-", None),
            ("a0e-ebc99", None),
            ("a0eebc99--9c0b-4ef8-bb6d-6bb9bd380a11", None),
            ("", None),
        ] {
            assert_eq!(uuid_canonical(i).as_deref(), o, "{i:?}");
        }
    }
}
