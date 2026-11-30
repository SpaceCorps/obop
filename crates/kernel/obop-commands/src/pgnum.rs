//! Exact decimals of any size, with the arithmetic of PostgreSQL's `numeric` that the aggregates of
//! D105 need: a sum that never overflows and keeps the largest scale, the quotient of `avg` at the
//! scale PostgreSQL's division selects (`select_div_scale`), `round` (half away from zero) and
//! `trunc`.
//!
//! This is what the in-memory evaluator uses where D105 says the database's answer is the
//! answer: the evaluator must give the digits PostgreSQL gives, so the differential test can
//! compare a `GROUP BY` statement with it byte for byte. Nothing here is on the hot path of the
//! database's own statement. The values are decimal digit vectors, so there is no limit to a sum
//! and nothing in it can overflow.
//!
//! The special values of an unconstrained `numeric` (`NaN` and the infinities, D104) are not
//! here: the document layout cannot hold them (`Slot::Dec` takes `-?digits(.digits)?`).

use std::cmp::Ordering;

/// A decimal number: `digits` (most significant first, no leading zeros, empty for zero) times
/// ten to the minus `scale`, negative when `neg`. The scale is the number of digits after the
/// point that the text of the number shows, as PostgreSQL's `dscale` is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PgNum {
    neg: bool,
    digits: Vec<u8>,
    scale: u32,
}

/// PostgreSQL's `NUMERIC_MIN_SIG_DIGITS`: a quotient has at least this many significant digits.
const MIN_SIG_DIGITS: i64 = 16;
/// The digits of one base-10000 group of PostgreSQL's numeric.
const DEC_DIGITS: i64 = 4;
/// `NUMERIC_MAX_DISPLAY_SCALE`.
const MAX_DISPLAY_SCALE: i64 = 1000;

fn trim(d: &mut Vec<u8>) {
    let lead = d.iter().take_while(|x| **x == 0).count();
    d.drain(..lead);
}

/// `a + b` over digit vectors (most significant first).
fn add_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let (mut i, mut j, mut carry) = (a.len(), b.len(), 0u8);
    while i > 0 || j > 0 || carry > 0 {
        let x = if i > 0 {
            i -= 1;
            a[i]
        } else {
            0
        };
        let y = if j > 0 {
            j -= 1;
            b[j]
        } else {
            0
        };
        let s = x + y + carry;
        out.push(s % 10);
        carry = s / 10;
    }
    out.reverse();
    trim(&mut out);
    out
}

fn cmp_mag(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// `a - b` for `a >= b`.
fn sub_mag(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    let (mut i, mut j, mut borrow) = (a.len(), b.len(), 0i8);
    while i > 0 {
        i -= 1;
        let x = a[i] as i8;
        let y = if j > 0 {
            j -= 1;
            b[j] as i8
        } else {
            0
        };
        let mut d = x - y - borrow;
        if d < 0 {
            d += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(d as u8);
    }
    out.reverse();
    trim(&mut out);
    out
}

/// `a * m`.
fn mul_small(a: &[u8], m: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len() + 20);
    let mut carry: u128 = 0;
    for d in a.iter().rev() {
        let p = u128::from(*d) * u128::from(m) + carry;
        out.push((p % 10) as u8);
        carry = p / 10;
    }
    while carry > 0 {
        out.push((carry % 10) as u8);
        carry /= 10;
    }
    out.reverse();
    trim(&mut out);
    out
}

/// `a / n`: the quotient digits and the remainder.
fn div_small(a: &[u8], n: u64) -> (Vec<u8>, u64) {
    let mut out = Vec::with_capacity(a.len());
    let mut rem: u128 = 0;
    for d in a {
        rem = rem * 10 + u128::from(*d);
        out.push((rem / u128::from(n)) as u8);
        rem %= u128::from(n);
    }
    trim(&mut out);
    (out, rem as u64)
}

/// `a + 1`.
fn inc(a: &[u8]) -> Vec<u8> {
    add_mag(a, &[1])
}

impl PgNum {
    pub(crate) fn zero(scale: u32) -> PgNum {
        PgNum {
            neg: false,
            digits: Vec::new(),
            scale,
        }
    }

    /// A whole number.
    pub(crate) fn from_i64(v: i64) -> PgNum {
        PgNum::from_units(i128::from(v), 0)
    }

    /// `units` times ten to the minus `scale`.
    pub(crate) fn from_units(units: i128, scale: u32) -> PgNum {
        let mut digits: Vec<u8> = units
            .unsigned_abs()
            .to_string()
            .bytes()
            .map(|b| b - b'0')
            .collect();
        trim(&mut digits);
        PgNum {
            neg: units < 0 && !digits.is_empty(),
            digits,
            scale,
        }
    }

    /// A number as PostgreSQL writes a `numeric` of finite value: `-?digits(.digits)?`.
    pub(crate) fn parse(s: &str) -> Option<PgNum> {
        let (neg, body) = match s.strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, s),
        };
        let (int, frac) = body.split_once('.').unwrap_or((body, ""));
        if int.is_empty() || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut digits: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
        trim(&mut digits);
        Some(PgNum {
            neg: neg && !digits.is_empty(),
            digits,
            scale: frac.len() as u32,
        })
    }

    pub(crate) fn scale(&self) -> u32 {
        self.scale
    }

    /// The same value with `scale` digits after the point, at least the number's own.
    fn padded(&self, scale: u32) -> Vec<u8> {
        let mut d = self.digits.clone();
        if !d.is_empty() {
            d.extend(std::iter::repeat_n(0, (scale - self.scale) as usize));
        }
        d
    }

    /// The exact sum, at the larger of the two scales (PostgreSQL's `numeric_add`).
    pub(crate) fn add(&self, o: &PgNum) -> PgNum {
        let scale = self.scale.max(o.scale);
        let (a, b) = (self.padded(scale), o.padded(scale));
        if self.neg == o.neg {
            let digits = add_mag(&a, &b);
            return PgNum {
                neg: self.neg && !digits.is_empty(),
                digits,
                scale,
            };
        }
        match cmp_mag(&a, &b) {
            Ordering::Equal => PgNum::zero(scale),
            Ordering::Greater => PgNum {
                neg: self.neg,
                digits: sub_mag(&a, &b),
                scale,
            },
            Ordering::Less => PgNum {
                neg: o.neg,
                digits: sub_mag(&b, &a),
                scale,
            },
        }
    }

    /// Compare by value (`1.5` and `1.50` are equal).
    pub(crate) fn cmp_value(&self, o: &PgNum) -> Ordering {
        let scale = self.scale.max(o.scale);
        let (a, b) = (self.padded(scale), o.padded(scale));
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_mag(&a, &b),
            (true, true) => cmp_mag(&b, &a),
        }
    }

    /// The text PostgreSQL writes for a `numeric` of this value and scale.
    pub(crate) fn to_text(&self) -> String {
        let mut s = String::new();
        if self.neg {
            s.push('-');
        }
        let scale = self.scale as usize;
        let n = self.digits.len();
        let digit = |d: u8| char::from(b'0' + d);
        if n > scale {
            s.extend(self.digits[..n - scale].iter().map(|d| digit(*d)));
        } else {
            s.push('0');
        }
        if scale > 0 {
            s.push('.');
            let zeros = scale.saturating_sub(n);
            s.extend(std::iter::repeat_n('0', zeros));
            let from = n.saturating_sub(scale);
            let frac = &self.digits[from..];
            s.extend(frac.iter().map(|d| digit(*d)));
        }
        s
    }

    /// The value as an `i64` when its scale is 0 and it fits.
    pub(crate) fn as_i64(&self) -> Option<i64> {
        if self.scale != 0 {
            return None;
        }
        self.to_text().parse().ok()
    }

    /// Drop digits below `scale`, rounding the last one that stays half away from zero when
    /// `round` (PostgreSQL's `round(x, scale)`), or cutting them (`trunc(x, scale)`). A larger
    /// scale pads with zeros, as PostgreSQL does.
    fn cut(&self, scale: u32, round: bool) -> PgNum {
        if scale >= self.scale {
            return PgNum {
                neg: self.neg,
                digits: self.padded(scale),
                scale,
            };
        }
        let drop = (self.scale - scale) as usize;
        let n = self.digits.len();
        let (keep, first_dropped): (Vec<u8>, u8) = if n > drop {
            (self.digits[..n - drop].to_vec(), self.digits[n - drop])
        } else if n == drop {
            (Vec::new(), self.digits.first().copied().unwrap_or(0))
        } else {
            (Vec::new(), 0)
        };
        let mut digits = if round && first_dropped >= 5 {
            inc(&keep)
        } else {
            keep
        };
        trim(&mut digits);
        PgNum {
            neg: self.neg && !digits.is_empty(),
            digits,
            scale,
        }
    }

    /// `round(self, scale)`: half away from zero.
    pub(crate) fn round(&self, scale: u32) -> PgNum {
        self.cut(scale, true)
    }

    /// `trunc(self, scale)`.
    pub(crate) fn trunc(&self, scale: u32) -> PgNum {
        self.cut(scale, false)
    }

    /// The weight and the first digit of the number in PostgreSQL's base 10000, as
    /// `select_div_scale` reads them: the weight of the first non-zero group, which is that
    /// group's value. A zero has weight 0 and first digit 0.
    fn weight_and_first(&self) -> (i64, i64) {
        if self.digits.is_empty() {
            return (0, 0);
        }
        let scale = self.scale as usize;
        let n = self.digits.len();
        if n > scale {
            let int_len = n - scale;
            let groups = int_len.div_ceil(4);
            let lead = int_len - 4 * (groups - 1);
            let first = self.digits[..lead]
                .iter()
                .fold(0i64, |a, d| a * 10 + i64::from(*d));
            (groups as i64 - 1, first)
        } else {
            // Below one: the fractional digits, with the zeros between the point and the first
            // digit, in groups of four from the point.
            let mut frac = vec![0u8; scale - n];
            frac.extend_from_slice(&self.digits);
            let at = frac.iter().position(|d| *d != 0).unwrap_or(0);
            let group = at / 4;
            let mut first = 0i64;
            for k in 0..4 {
                first = first * 10 + i64::from(frac.get(group * 4 + k).copied().unwrap_or(0));
            }
            (-(group as i64) - 1, first)
        }
    }

    /// PostgreSQL's `select_div_scale` for `self / n`.
    fn div_scale(&self, n: u64) -> u32 {
        let (w1, f1) = self.weight_and_first();
        let divisor = PgNum::from_units(i128::from(n), 0);
        let (w2, f2) = divisor.weight_and_first();
        let mut qweight = w1 - w2;
        if f1 <= f2 {
            qweight -= 1;
        }
        let mut rscale = MIN_SIG_DIGITS - qweight * DEC_DIGITS;
        rscale = rscale.max(i64::from(self.scale));
        rscale = rscale.max(0);
        rscale = rscale.min(MAX_DISPLAY_SCALE);
        rscale as u32
    }

    /// `self / n` as PostgreSQL's `numeric_div` does it, which is what `avg` is: at the scale
    /// `select_div_scale` picks, rounded half away from zero in the last digit. `n` is the
    /// number of values and at least 1.
    pub(crate) fn avg(&self, n: u64) -> PgNum {
        let rscale = self.div_scale(n);
        // self = digits / 10^scale; at `rscale` the quotient is digits * 10^(rscale - scale) / n.
        let mut num = self.digits.clone();
        if !num.is_empty() {
            num.extend(std::iter::repeat_n(0, (rscale - self.scale) as usize));
        }
        let (mut q, rem) = div_small(&num, n);
        if u128::from(rem) * 2 >= u128::from(n) {
            q = inc(&q);
        }
        trim(&mut q);
        PgNum {
            neg: self.neg && !q.is_empty(),
            digits: q,
            scale: rscale,
        }
    }

    /// `self / n` rounded once to `scale` digits, ties to the even digit.
    pub(crate) fn div_half_even(&self, n: u64, scale: u32) -> PgNum {
        // self / n = digits / (10^self.scale * n). Bring it to `scale` digits.
        let (q, up) = if scale >= self.scale {
            // digits * 10^(scale - self.scale) / n: an exact short division.
            let mut num = self.digits.clone();
            if !num.is_empty() {
                num.extend(std::iter::repeat_n(0, (scale - self.scale) as usize));
            }
            let (q, rem) = div_small(&num, n);
            let twice = u128::from(rem) * 2;
            let up = match twice.cmp(&u128::from(n)) {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => q.last().copied().unwrap_or(0) % 2 == 1,
            };
            (q, up)
        } else {
            // digits / n, then drop k digits: the dropped part is (r1 + n * low) / (n * 10^k).
            let k = (self.scale - scale) as usize;
            let (q1, r1) = div_small(&self.digits, n);
            let m = q1.len();
            let (high, low) = if m > k {
                (q1[..m - k].to_vec(), q1[m - k..].to_vec())
            } else {
                let mut pad = vec![0u8; k - m];
                pad.extend_from_slice(&q1);
                (Vec::new(), pad)
            };
            let mut low = low;
            trim(&mut low);
            let frac = add_mag(
                &mul_small(&low, n),
                &r1.to_string()
                    .bytes()
                    .map(|b| b - b'0')
                    .collect::<Vec<u8>>(),
            );
            let mut den = vec![1u8];
            den.extend(std::iter::repeat_n(0, k));
            let den = mul_small(&den, n);
            let twice = mul_small(&frac, 2);
            let up = match cmp_mag(&twice, &den) {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => high.last().copied().unwrap_or(0) % 2 == 1,
            };
            (high, up)
        };
        let mut digits = if up { inc(&q) } else { q };
        trim(&mut digits);
        PgNum {
            neg: self.neg && !digits.is_empty(),
            digits,
            scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> PgNum {
        PgNum::parse(s).unwrap()
    }

    #[test]
    fn text_round_trips_at_the_scale() {
        for s in [
            "0",
            "0.00",
            "1.5",
            "1.50",
            "-1.25",
            "100",
            "0.0001",
            "-0.0001",
            "12345678901234.1234",
        ] {
            assert_eq!(n(s).to_text(), s, "{s}");
        }
        assert_eq!(PgNum::from_i64(i64::MIN).to_text(), "-9223372036854775808");
        assert_eq!(PgNum::from_units(-5, 2).to_text(), "-0.05");
    }

    #[test]
    fn a_sum_is_exact_and_keeps_the_largest_scale() {
        assert_eq!(n("1.5").add(&n("2.625")).to_text(), "4.125");
        assert_eq!(n("1.50").add(&n("1")).to_text(), "2.50");
        // Beyond 64 bits, and beyond 128.
        let big = PgNum::from_i64(i64::MAX).add(&PgNum::from_i64(i64::MAX));
        assert_eq!(big.to_text(), "18446744073709551614");
        assert_eq!(big.as_i64(), None);
        let mut s = PgNum::zero(0);
        for _ in 0..50 {
            s = s.add(&n("99999999999999999999999999999999999999"));
        }
        assert_eq!(s.to_text(), "4999999999999999999999999999999999999950");
        // Opposite signs, equal magnitudes: zero, never negative zero.
        assert_eq!(n("1.5").add(&n("-1.5")).to_text(), "0.0");
        assert_eq!(n("-2").add(&n("5")).to_text(), "3");
        assert_eq!(n("2").add(&n("-5")).to_text(), "-3");
    }

    /// The four averages that D105 checked by hand on PostgreSQL 18.7, and more.
    #[test]
    fn avg_has_postgresql_division_scale() {
        let avg = |sum: &str, count: u64| n(sum).avg(count).to_text();
        assert_eq!(avg("3", 2), "1.5000000000000000");
        assert_eq!(avg("300001", 2), "150000.500000000000");
        assert_eq!(avg("0.003", 2), "0.00150000000000000000");
        assert_eq!(avg("4", 3), "1.3333333333333333");
        assert_eq!(avg("7", 3), "2.3333333333333333");
        // The input's scale of 18 wins over 16 digits.
        assert_eq!(avg("3.123456789012345678", 2), "1.561728394506172839");
        // Half away from zero, in both directions.
        assert_eq!(avg("2", 3), "0.66666666666666666667");
        assert_eq!(avg("-2", 3), "-0.66666666666666666667");
        assert_eq!(avg("0", 4), "0.00000000000000000000");
        assert_eq!(avg("2", 2), "1.00000000000000000000");
    }

    #[test]
    fn round_and_trunc_are_postgresql_s() {
        assert_eq!(n("2.5").round(0).to_text(), "3");
        assert_eq!(n("-2.5").round(0).to_text(), "-3");
        assert_eq!(n("2.4999").round(0).to_text(), "2");
        assert_eq!(n("0.5").round(0).to_text(), "1");
        assert_eq!(n("0.05").round(1).to_text(), "0.1");
        assert_eq!(n("0.04").round(1).to_text(), "0.0");
        assert_eq!(n("-0.04").round(1).to_text(), "0.0");
        assert_eq!(n("9.99").round(1).to_text(), "10.0");
        assert_eq!(n("1.239").trunc(2).to_text(), "1.23");
        assert_eq!(n("-1.239").trunc(2).to_text(), "-1.23");
        assert_eq!(n("1.5").round(4).to_text(), "1.5000");
        assert_eq!(n("1.5").trunc(3).to_text(), "1.500");
    }

    #[test]
    fn half_even_is_one_rounding_of_the_exact_quotient() {
        // 5 / 2 = 2.5 at scale 0: ties to even.
        assert_eq!(n("5").div_half_even(2, 0).to_text(), "2");
        assert_eq!(n("7").div_half_even(2, 0).to_text(), "4");
        assert_eq!(n("-7").div_half_even(2, 0).to_text(), "-4");
        assert_eq!(n("1").div_half_even(3, 2).to_text(), "0.33");
        assert_eq!(n("2").div_half_even(3, 2).to_text(), "0.67");
        // The input has more digits than the output keeps.
        assert_eq!(n("0.25").div_half_even(1, 1).to_text(), "0.2");
        assert_eq!(n("0.35").div_half_even(1, 1).to_text(), "0.4");
        assert_eq!(n("0.351").div_half_even(1, 1).to_text(), "0.4");
        assert_eq!(n("0.249").div_half_even(1, 1).to_text(), "0.2");
        assert_eq!(n("0.5").div_half_even(4, 1).to_text(), "0.1");
        assert_eq!(n("0.5").div_half_even(4, 2).to_text(), "0.12");
        assert_eq!(n("0.7").div_half_even(4, 2).to_text(), "0.18");
        assert_eq!(n("0.5").div_half_even(4, 3).to_text(), "0.125");
    }

    #[test]
    fn values_compare_whatever_their_spelling() {
        assert_eq!(n("1.5").cmp_value(&n("1.50")), Ordering::Equal);
        assert_eq!(n("-1.5").cmp_value(&n("1.5")), Ordering::Less);
        assert_eq!(n("-1.5").cmp_value(&n("-1.51")), Ordering::Greater);
        assert_eq!(n("0").cmp_value(&n("0.000")), Ordering::Equal);
    }
}
