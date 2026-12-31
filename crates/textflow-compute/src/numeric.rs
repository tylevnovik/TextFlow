//! Comparison keys only. Preserve JSON integers and integer labels until the
//! comparison, without changing the original fields or arithmetic operators.
use serde_json::{Number, Value};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Numeric {
    Integer(i128),
    Float(f64),
}

impl Numeric {
    fn json(n: &Number) -> Self {
        match n.as_i128() {
            Some(i) => Self::Integer(i),
            None => Self::Float(n.as_f64().expect("finite JSON number")),
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Ok(i) = text.parse() {
            return Some(Self::Integer(i));
        }
        let f = text.parse::<f64>().ok()?;
        f.is_finite().then_some(Self::Float(f))
    }

    pub(crate) fn read(value: &Value) -> Option<Self> {
        match value {
            Value::Number(n) => Some(Self::json(n)),
            Value::String(s) => Self::parse(s),
            _ => None,
        }
    }
}

fn compare_integer_float(i: i128, f: f64) -> Ordering {
    // The cast saturates outside [-2^127, 2^127). Check the bounds first.
    if f >= -(i128::MIN as f64) {
        return Ordering::Less;
    }
    if f < i128::MIN as f64 {
        return Ordering::Greater;
    }
    // Only convert i back when it is the integral part of f. In that case
    // it is exactly representable, even for floats with very large exponents.
    i.cmp(&(f as i128))
        .then_with(|| (i as f64).partial_cmp(&f).unwrap())
}

impl Ord for Numeric {
    fn cmp(&self, other: &Self) -> Ordering {
        match (*self, *other) {
            (Self::Integer(a), Self::Integer(b)) => a.cmp(&b),
            (Self::Float(a), Self::Float(b)) => a.partial_cmp(&b).unwrap(),
            (Self::Integer(i), Self::Float(f)) => compare_integer_float(i, f),
            (Self::Float(f), Self::Integer(i)) => compare_integer_float(i, f).reverse(),
        }
    }
}

impl PartialOrd for Numeric {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Numeric {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Numeric {}

/// Result grids sort JSON numbers without coercing text identifiers. Retain
/// the grid's signed-zero order, while filtering treats both zeros as equal.
pub fn compare_numbers(a: &Number, b: &Number) -> Ordering {
    let (a, b) = (Numeric::json(a), Numeric::json(b));
    let negative_zero = |n| matches!(n, Numeric::Float(f) if f == 0. && f.is_sign_negative());
    a.cmp(&b)
        .then_with(|| negative_zero(b).cmp(&negative_zero(a)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mixed_keys_are_ordered_across_signed_unsigned_and_float_boundaries() {
        let base = 1_i64 << 53;
        let ascending = [
            json!(-f64::MAX),
            json!(i128::MIN.to_string()),
            json!(i64::MIN),
            json!(i64::MIN + 1),
            json!(-base - 1),
            json!(-(base as f64)),
            json!(-base + 1),
            json!(-1.5),
            json!(-1),
            json!(-0.25),
            json!(0),
            json!(0.5),
            json!(1),
            json!(base as f64),
            json!(base + 1),
            json!(base + 2),
            json!(i64::MAX),
            json!(i64::MAX as u64 + 1),
            json!(u64::MAX - 1),
            json!(u64::MAX),
            json!(u64::MAX as f64),
            json!(i128::MAX.to_string()),
            json!(i128::MAX as f64),
            json!(f64::MAX),
        ];
        for (i, a) in ascending.iter().enumerate() {
            for (j, b) in ascending.iter().enumerate() {
                let left = Numeric::read(a).unwrap();
                let right = Numeric::read(b).unwrap();
                assert_eq!(left.cmp(&right), i.cmp(&j), "{a} vs {b}");
                if let (Value::Number(x), Value::Number(y)) = (a, b) {
                    assert_eq!(compare_numbers(x, y), i.cmp(&j), "{a} vs {b}");
                }
            }
        }
        assert_eq!(Numeric::parse("  +0001 "), Numeric::parse("1.0"));
        assert_eq!(Numeric::parse("-0.0"), Numeric::parse("0"));
        assert!(compare_numbers(&Number::from_f64(-0.).unwrap(), &Number::from(0)).is_lt());
        for text in ["", "N/A", "NaN", "-inf", "1e500"] {
            assert!(Numeric::parse(text).is_none());
        }
    }
}
