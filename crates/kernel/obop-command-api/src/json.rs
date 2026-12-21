//! JSON conversion for the network surfaces.

use crate::Value;
use serde_json::{Map, Number, Value as J};

impl Value {
    pub fn from_json(j: &J) -> Value {
        match j {
            J::Null => Value::Null,
            J::Bool(b) => Value::Bool(*b),
            J::Number(n) => n
                .as_i64()
                .map_or_else(|| Value::Num(n.to_string()), Value::Int),
            J::String(s) => Value::Text(s.clone()),
            J::Array(a) => Value::List(a.iter().map(Value::from_json).collect()),
            J::Object(o) => Value::Map(
                o.iter()
                    .map(|(k, v)| (k.clone(), Value::from_json(v)))
                    .collect(),
            ),
        }
    }

    pub fn to_json(&self) -> J {
        match self {
            Value::Null => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Int(i) => J::Number(Number::from(*i)),
            Value::Num(n) => num_to_json(n),
            Value::Text(t) => J::String(t.clone()),
            Value::List(l) => J::Array(l.iter().map(Value::to_json).collect()),
            Value::Map(m) => J::Object(
                m.iter()
                    .map(|(k, v)| (k.clone(), v.to_json()))
                    .collect::<Map<_, _>>(),
            ),
        }
    }
}

/// The JSON form of the digits of a `Value::Num`. `serde_json` (without `arbitrary_precision`)
/// keeps a whole number exactly only up to the 64-bit range, and turns any other number into an
/// `f64`; a whole number outside both ranges (the sum of many large values) would lose its low
/// digits on the wire. It goes out as a JSON string with every digit instead, the same rule as a
/// decimal's.
fn num_to_json(n: &str) -> J {
    let whole = n.strip_prefix('-').unwrap_or(n);
    if !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit()) {
        return match n.parse::<i64>() {
            Ok(i) => J::Number(Number::from(i)),
            Err(_) => n
                .parse::<u64>()
                .map_or_else(|_| J::String(n.to_string()), |u| J::Number(Number::from(u))),
        };
    }
    n.parse::<Number>()
        .map_or_else(|_| J::String(n.to_string()), J::Number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_numbers_beyond_64_bits_keep_every_digit() {
        // 3 x i64::MAX and its negative: no `f64` may touch them.
        for n in ["27670116110564327421", "-27670116110564327421"] {
            assert_eq!(Value::Num(n.into()).to_json(), J::String(n.into()));
        }
        // Inside 64 bits (signed or unsigned) it stays a JSON number, digit for digit.
        for n in [
            "9223372036854775807",
            "18446744073709551615",
            "-9223372036854775808",
        ] {
            assert_eq!(Value::Num(n.into()).to_json().to_string(), n);
        }
        // Not a whole number: a float, as before.
        assert_eq!(Value::Num("12.5".into()).to_json().to_string(), "12.5");
    }

    #[test]
    fn round_trip() {
        let j: J = serde_json::json!({"a": [1, "x", null, true], "b": {"c": 2}});
        assert_eq!(Value::from_json(&j).to_json(), j);
    }
}
