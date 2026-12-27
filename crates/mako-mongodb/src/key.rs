//! Equality keys for document identifiers. These bytes do not encode sort order.
use crate::error::{Error, Result};
use bson::{doc, Bson, Decimal128, Document};
use num_bigint::BigUint;
use std::cmp::Ordering;

pub(crate) fn compare_numbers(left: &Bson, right: &Bson) -> Result<Ordering> {
    let number = |value: &Bson| match value {
        Bson::Int32(value) => Ok(Number::integer(i64::from(*value))),
        Bson::Int64(value) => Ok(Number::integer(*value)),
        Bson::Double(value) => Ok(Number::double(*value)),
        Bson::Decimal128(value) => Number::decimal(value),
        _ => Err(Error::new(1, "InternalError", "expected a numeric value")),
    };
    Ok(number(left)?.compare(&number(right)?))
}

pub(crate) fn numeric_integer(value: &Bson) -> Result<Option<i64>> {
    let number = match value {
        Bson::Int32(value) => Number::integer(i64::from(*value)),
        Bson::Int64(value) => Number::integer(*value),
        Bson::Double(value) => Number::double(*value),
        Bson::Decimal128(value) => Number::decimal(value)?,
        _ => return Ok(None),
    };
    Ok(number.as_integer())
}

/// Truncate toward zero, rejecting nonfinite and out-of-range results. Query
/// `$mod` uses this conversion for operands and stored values, unlike the
/// rounded, saturating conversion used by find's count options.
pub(crate) fn numeric_truncated_integer(value: &Bson) -> Result<Option<i64>> {
    match value {
        Bson::Int32(value) => Ok(Some(i64::from(*value))),
        Bson::Int64(value) => Ok(Some(*value)),
        Bson::Double(value) => Ok((value.is_finite()
            && *value >= i64::MIN as f64
            && *value < -(i64::MIN as f64))
            .then_some(*value as i64)),
        Bson::Decimal128(value) => {
            let Number::Finite {
                negative,
                coefficient,
                two,
                five,
            } = Number::decimal(value)?
            else {
                return Ok(None);
            };
            let numerator = (BigUint::from(coefficient) << two.max(0) as usize)
                * BigUint::from(5u8).pow(five.max(0) as u32);
            let denominator = (BigUint::from(1u8) << (-two).max(0) as usize)
                * BigUint::from(5u8).pow((-five).max(0) as u32);
            let truncated = numerator / denominator;
            let maximum = if negative {
                1u64 << 63
            } else {
                i64::MAX as u64
            };
            if truncated > BigUint::from(maximum) {
                return Ok(None);
            }
            let magnitude = truncated.to_u64_digits().first().copied().unwrap_or(0);
            Ok(Some(if negative {
                (magnitude as i64).wrapping_neg()
            } else {
                magnitude as i64
            }))
        }
        _ => Ok(None),
    }
}

pub(crate) fn numeric_i32(value: &Bson) -> Result<Option<i32>> {
    Ok(numeric_i64(value)?
        .map(|value| value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32))
}

pub(crate) fn numeric_i64(value: &Bson) -> Result<Option<i64>> {
    Ok(Some(match value {
        Bson::Int32(value) => i64::from(*value),
        Bson::Int64(value) => *value,
        Bson::Double(value) => *value as i64,
        Bson::Decimal128(value) => match Number::decimal(value)? {
            Number::Nan => 0,
            Number::Infinity(negative) => {
                if negative {
                    i64::MIN
                } else {
                    i64::MAX
                }
            }
            Number::Finite {
                negative,
                coefficient,
                two,
                five,
            } => {
                let numerator = (BigUint::from(coefficient) << two.max(0) as usize)
                    * BigUint::from(5u8).pow(five.max(0) as u32);
                let denominator = (BigUint::from(1u8) << (-two).max(0) as usize)
                    * BigUint::from(5u8).pow((-five).max(0) as u32);
                let mut rounded = &numerator / &denominator;
                let twice_remainder = (numerator % &denominator) << 1usize;
                if twice_remainder > denominator
                    || (twice_remainder == denominator && rounded.bit(0))
                {
                    rounded += 1u8;
                }
                let maximum = if negative {
                    1u64 << 63
                } else {
                    i64::MAX as u64
                };
                if rounded >= BigUint::from(maximum) {
                    if negative {
                        i64::MIN
                    } else {
                        i64::MAX
                    }
                } else {
                    let magnitude = rounded.to_u64_digits().first().copied().unwrap_or(0) as i64;
                    if negative {
                        -magnitude
                    } else {
                        magnitude
                    }
                }
            }
        },
        _ => return Ok(None),
    }))
}

pub(crate) fn encode_id(id: &Bson) -> Result<Vec<u8>> {
    encode_value(id, 0)
}

pub(crate) fn ordered_number(value: &Bson, output: &mut Vec<u8>) -> Result<()> {
    let number = match value {
        Bson::Int32(value) => Number::integer(i64::from(*value)),
        Bson::Int64(value) => Number::integer(*value),
        Bson::Double(value) => Number::double(*value),
        Bson::Decimal128(value) => Number::decimal(value)?,
        _ => {
            return Err(Error::new(
                1,
                "InternalError",
                "expected a numeric index key",
            ))
        }
    };
    match number {
        Number::Nan => output.push(0),
        Number::Infinity(negative) => output.push(if negative { 1 } else { 5 }),
        Number::Finite { coefficient: 0, .. } => output.push(3),
        Number::Finite {
            negative,
            coefficient,
            two,
            five,
        } => {
            // Every BSON number has a finite decimal expansion. Align its
            // powers of two and five exactly, without rounding through f64.
            let power = two.min(five);
            let magnitude = (BigUint::from(coefficient) << (two - power) as usize)
                * BigUint::from(5u8).pow((five - power) as u32);
            let digits = magnitude.to_str_radix(10);
            let exponent = digits.len() as i32 + power;
            output.push(if negative { 2 } else { 4 });
            let start = output.len();
            output.extend(((exponent as u32) ^ (1 << 31)).to_be_bytes());
            output.extend(digits.trim_end_matches('0').as_bytes());
            output.push(0);
            if negative {
                for byte in &mut output[start..] {
                    *byte = !*byte;
                }
            }
        }
    }
    Ok(())
}

fn encode_value(id: &Bson, depth: usize) -> Result<Vec<u8>> {
    if depth > 200 {
        return Err(Error::bad_value(
            "identifier nesting exceeds the decoder limit",
        ));
    }
    let numeric = match id {
        Bson::Int32(value) => Some(Number::integer(i64::from(*value))),
        Bson::Int64(value) => Some(Number::integer(*value)),
        Bson::Double(value) => Some(Number::double(*value)),
        Bson::Decimal128(value) => Some(Number::decimal(value)?),
        _ => None,
    };
    if let Some(numeric) = numeric {
        return numeric.encode();
    }
    match id {
        Bson::Document(document) => encode_document(document, depth),
        Bson::Array(values) => {
            let mut key = vec![0, 0, 0, 0, 3];
            for value in values {
                component(&mut key, &encode_value(value, depth + 1)?)?;
            }
            Ok(key)
        }
        Bson::JavaScriptCodeWithScope(value) => {
            let mut key = vec![0, 0, 0, 0, 4];
            component(&mut key, value.code.as_bytes())?;
            component(&mut key, &encode_document(&value.scope, depth + 1)?)?;
            Ok(key)
        }
        Bson::Symbol(value) => bson_key(Bson::String(value.clone())),
        Bson::RawLegacy(value) => match value.as_ref() {
            bson::RawLegacy::Symbol(value) => bson_key(Bson::from_string_bytes(value.clone())),
            bson::RawLegacy::JavaScriptCodeWithScope { code, scope } => {
                let mut key = vec![0, 0, 0, 0, 4];
                component(&mut key, code)?;
                component(&mut key, &encode_document(scope, depth + 1)?)?;
                Ok(key)
            }
            _ => bson_key(id.clone()),
        },
        _ => bson_key(id.clone()),
    }
}

fn encode_document(document: &Document, depth: usize) -> Result<Vec<u8>> {
    let mut key = vec![0, 0, 0, 0, 2];
    for (name, value) in document {
        component(&mut key, name.as_bytes())?;
        component(&mut key, &encode_value(value, depth + 1)?)?;
    }
    Ok(key)
}

fn component(key: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    let length =
        u32::try_from(bytes.len()).map_err(|_| Error::bad_value("identifier too large"))?;
    key.extend(length.to_be_bytes());
    key.extend(bytes);
    Ok(())
}

pub(crate) fn validate_id(id: &Bson) -> Result<()> {
    if crate::legacy_value::is_regex(id)
        || matches!(
            id,
            Bson::Array(_) | Bson::RegularExpression(_) | Bson::Undefined
        )
    {
        return Err(Error::new(
            53,
            "InvalidIdField",
            format!(
                "The '_id' value cannot be of type {}",
                crate::command::bson_type_name(id)
            ),
        ));
    }
    validate_fields(id, 0)
}

fn validate_fields(value: &Bson, depth: usize) -> Result<()> {
    if depth > 200 {
        return Err(Error::bad_value(
            "identifier nesting exceeds the decoder limit",
        ));
    }
    match value {
        Bson::Document(document) => {
            let mut fields = document.iter().peekable();
            // A DBRef starts with a string $ref followed immediately by $id.
            // MongoDB permits any referenced id without validating its fields.
            if fields.peek().is_some_and(|(name, value)| {
                name.as_str() == Some("$ref") && value.as_string_bytes().is_some()
            }) {
                fields.next();
                if !fields.next().is_some_and(|(name, _)| name == "$id") {
                    return Err(dollar_field());
                }
                if fields
                    .peek()
                    .is_some_and(|(name, _)| name.as_str() == Some("$db"))
                    && fields.next().unwrap().1.as_string_bytes().is_none()
                {
                    return Err(dollar_field());
                }
            }
            for (name, value) in fields {
                if name.starts_with('$') {
                    return Err(Error::new(
                        52,
                        "DollarPrefixedFieldName",
                        format!("_id fields may not contain '$'-prefixed fields: {name} is not valid for storage."),
                    ));
                }
                validate_fields(value, depth + 1)?;
            }
        }
        Bson::Array(values) => {
            for value in values {
                validate_fields(value, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}

fn dollar_field() -> Error {
    Error::new(
        52,
        "DollarPrefixedFieldName",
        "_id fields may not contain '$'-prefixed fields",
    )
}

fn bson_key(value: Bson) -> Result<Vec<u8>> {
    crate::codec::encode(&doc! { "": value })
}

enum Number {
    Nan,
    Infinity(bool),
    // The exact value is (-1)^negative * coefficient * 2^two * 5^five.
    // Removing factors of 2 and 5 gives one representation shared by binary
    // floats, decimal floats and integers, without rounding or big integers.
    Finite {
        negative: bool,
        coefficient: u128,
        two: i32,
        five: i32,
    },
}

impl Number {
    fn compare(&self, other: &Self) -> Ordering {
        use Number::*;
        match (self, other) {
            (Nan, Nan) => Ordering::Equal,
            (Nan, _) | (Infinity(true), Finite { .. }) | (Finite { .. }, Infinity(false)) => {
                Ordering::Less
            }
            (_, Nan) | (Finite { .. }, Infinity(true)) | (Infinity(false), Finite { .. }) => {
                Ordering::Greater
            }
            (Infinity(left), Infinity(right)) => right.cmp(left),
            (
                Finite {
                    negative: ln,
                    coefficient: lc,
                    two: lt,
                    five: lf,
                },
                Finite {
                    negative: rn,
                    coefficient: rc,
                    two: rt,
                    five: rf,
                },
            ) => {
                if ln != rn {
                    return rn.cmp(ln);
                }
                let magnitude = if lc == &0 || rc == &0 || (lt == rt && lf == rf) {
                    lc.cmp(rc)
                } else {
                    // Align the exact powers before comparing. BSON bounds the
                    // exponents, so even extreme Decimal128 values need only
                    // a few KiB of integer storage.
                    let two = *lt.min(rt);
                    let five = *lf.min(rf);
                    let scale = |coefficient: u128, t: i32, f: i32| {
                        (BigUint::from(coefficient) << (t - two) as usize)
                            * BigUint::from(5u8).pow((f - five) as u32)
                    };
                    scale(*lc, *lt, *lf).cmp(&scale(*rc, *rt, *rf))
                };
                if *ln {
                    magnitude.reverse()
                } else {
                    magnitude
                }
            }
        }
    }

    fn finite(negative: bool, mut coefficient: u128, mut two: i32, mut five: i32) -> Self {
        if coefficient == 0 {
            return Self::Finite {
                negative: false,
                coefficient: 0,
                two: 0,
                five: 0,
            };
        }
        let twos = coefficient.trailing_zeros();
        coefficient >>= twos;
        two += twos as i32;
        while coefficient.is_multiple_of(5) {
            coefficient /= 5;
            five += 1;
        }
        Self::Finite {
            negative,
            coefficient,
            two,
            five,
        }
    }

    fn integer(value: i64) -> Self {
        Self::finite(value < 0, u128::from(value.unsigned_abs()), 0, 0)
    }

    fn double(value: f64) -> Self {
        if value.is_nan() {
            return Self::Nan;
        }
        let negative = value.is_sign_negative();
        if value.is_infinite() {
            return Self::Infinity(negative);
        }
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        let fraction = bits & ((1u64 << 52) - 1);
        let (coefficient, two) = if exponent == 0 {
            (fraction, -1074)
        } else {
            (fraction | (1u64 << 52), exponent - 1023 - 52)
        };
        Self::finite(negative, u128::from(coefficient), two, 0)
    }

    fn decimal(value: &Decimal128) -> Result<Self> {
        // BSON's lossless decimal formatter also interprets noncanonical BID
        // coefficients as zero. Parsing its coefficient does not convert to f64.
        let text = value.to_string();
        let negative = text.starts_with('-');
        let unsigned = text.strip_prefix('-').unwrap_or(&text);
        if unsigned == "NaN" || unsigned == "sNaN" {
            return Ok(Self::Nan);
        }
        if unsigned == "Infinity" {
            return Ok(Self::Infinity(negative));
        }
        let invalid = || Error::new(1, "InternalError", "invalid Decimal128 representation");
        let (mantissa, power) = unsigned.split_once('E').unwrap_or((unsigned, "0"));
        let mut exponent: i32 = power.parse().map_err(|_| invalid())?;
        let (whole, fractional) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        exponent -= fractional.len() as i32;
        let coefficient: u128 = format!("{whole}{fractional}")
            .parse()
            .map_err(|_| invalid())?;
        Ok(Self::finite(negative, coefficient, exponent, exponent))
    }

    fn as_integer(&self) -> Option<i64> {
        let Self::Finite {
            negative,
            coefficient,
            two,
            five,
        } = self
        else {
            return None;
        };
        let value = coefficient
            .checked_mul(2u128.checked_pow(u32::try_from(*two).ok()?)?)?
            .checked_mul(5u128.checked_pow(u32::try_from(*five).ok()?)?)?;
        if *negative && value == 1u128 << 63 {
            return Some(i64::MIN);
        }
        let integer = i64::try_from(value).ok()?;
        Some(if *negative { -integer } else { integer })
    }

    fn encode(&self) -> Result<Vec<u8>> {
        if let Some(integer) = self.as_integer() {
            // Preserve the keys already stored by the original integer adapter.
            return bson_key(Bson::Int64(integer));
        }
        // The old encoding starts with a valid BSON length, which cannot be
        // zero. This prefix cannot collide with a BSON-encoded nonnumeric id.
        let mut key = vec![0, 0, 0, 0, 1];
        match self {
            Self::Nan => key.push(0),
            Self::Infinity(negative) => key.push(if *negative { 1 } else { 3 }),
            Self::Finite {
                negative,
                coefficient,
                two,
                five,
            } => {
                key.extend([2, u8::from(*negative)]);
                key.extend(coefficient.to_be_bytes());
                key.extend(two.to_be_bytes());
                key.extend(five.to_be_bytes());
            }
        }
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn decimal(value: &str) -> Bson {
        Bson::Decimal128(Decimal128::from_str(value).unwrap())
    }

    #[test]
    fn checked_truncation_preserves_integer_boundaries_without_rounding() {
        for (text, truncated) in [
            ("3.9", Some(3)),
            ("-3.9", Some(-3)),
            ("9223372036854775807.9", Some(i64::MAX)),
            ("-9223372036854775808.9", Some(i64::MIN)),
            ("9223372036854775808", None),
            ("-9223372036854775809", None),
            ("1E-6176", Some(0)),
            ("-1E-6176", Some(0)),
            ("1E+6111", None),
            ("NaN", None),
            ("sNaN", None),
            ("Infinity", None),
        ] {
            assert_eq!(
                numeric_truncated_integer(&decimal(text)).unwrap(),
                truncated
            );
        }
        assert_eq!(numeric_i64(&decimal("3.9")).unwrap(), Some(4));
        assert_eq!(numeric_integer(&decimal("3.9")).unwrap(), None);
        for (value, truncated) in [
            (3.9, Some(3)),
            (-3.9, Some(-3)),
            (i64::MIN as f64, Some(i64::MIN)),
            (i64::MAX as f64, None),
            (f64::NAN, None),
            (f64::INFINITY, None),
        ] {
            assert_eq!(
                numeric_truncated_integer(&Bson::Double(value)).unwrap(),
                truncated
            );
        }
    }

    #[test]
    fn complex_keys_preserve_field_order_and_normalize_nested_values() {
        let first = Bson::Document(doc! { "a": [1i32, { "b": 1.25 }], "c": 2 });
        let equal = Bson::Document(doc! { "a": [1i64, { "b": decimal("1.250") }], "c": 2.0 });
        assert_eq!(encode_id(&first).unwrap(), encode_id(&equal).unwrap());
        let reordered = Bson::Document(doc! { "c": 2, "a": [1i32, { "b": 1.25 }] });
        assert_ne!(encode_id(&first).unwrap(), encode_id(&reordered).unwrap());
        assert_ne!(
            encode_id(&Bson::Array(vec![1.into()])).unwrap(),
            encode_id(&Bson::Document(doc! { "0": 1 })).unwrap()
        );
        assert_eq!(
            encode_id(&Bson::Symbol("value".into())).unwrap(),
            encode_id(&Bson::String("value".into())).unwrap()
        );
        for value in [first, equal, reordered] {
            validate_id(&value).unwrap();
        }
        assert_eq!(validate_id(&Bson::Array(Vec::new())).unwrap_err().code, 53);
        assert_eq!(
            validate_id(&Bson::Document(doc! { "a": [{ "$bad": 1 }] }))
                .unwrap_err()
                .code,
            52
        );
        validate_id(&Bson::Document(
            doc! { "$ref": "target", "$id": { "$allowed": 1 } },
        ))
        .unwrap();
        assert_eq!(
            validate_id(&Bson::Document(
                doc! { "$ref": "target", "$id": 1, "other": { "$bad": 1 } }
            ))
            .unwrap_err()
            .code,
            52
        );
    }

    #[test]
    fn numeric_equality_preserves_precision_and_original_integer_keys() {
        let one = encode_id(&Bson::Int32(1)).unwrap();
        assert_eq!(one, bson_key(Bson::Int64(1)).unwrap());
        assert_eq!(one, encode_id(&Bson::Double(1.0)).unwrap());
        assert_eq!(one, encode_id(&decimal("1.00")).unwrap());
        assert_ne!(one, encode_id(&Bson::Boolean(true)).unwrap());
        assert_eq!(
            encode_id(&decimal("1.5000")).unwrap(),
            encode_id(&Bson::Double(1.5)).unwrap()
        );
        assert_ne!(
            encode_id(&decimal("1.1")).unwrap(),
            encode_id(&Bson::Double(1.1)).unwrap()
        );
        for value in [i64::MIN, -1, 0, 1, (1i64 << 53) + 1, i64::MAX] {
            let key = encode_id(&Bson::Int64(value)).unwrap();
            assert_eq!(key, bson_key(Bson::Int64(value)).unwrap());
            assert_eq!(key, encode_id(&decimal(&value.to_string())).unwrap());
        }
        assert_eq!(
            encode_id(&Bson::Int64(i64::MIN)).unwrap(),
            encode_id(&Bson::Double(i64::MIN as f64)).unwrap()
        );
        assert_ne!(
            encode_id(&Bson::Int64(i64::MAX)).unwrap(),
            encode_id(&Bson::Double(i64::MAX as f64)).unwrap()
        );
        assert_ne!(
            encode_id(&Bson::Int64((1i64 << 53) + 1)).unwrap(),
            encode_id(&Bson::Double(((1i64 << 53) + 1) as f64)).unwrap()
        );
    }

    #[test]
    fn zero_infinity_nan_and_subnormal_values_are_canonical() {
        let zero = encode_id(&Bson::Int32(0)).unwrap();
        for value in [Bson::Double(-0.0), decimal("-0E-6176"), decimal("0E+6111")] {
            assert_eq!(zero, encode_id(&value).unwrap());
        }
        for value in [
            decimal("NaN"),
            decimal("-sNaN"),
            Bson::Double(f64::from_bits(0xfff8000000000007)),
        ] {
            assert_eq!(
                encode_id(&Bson::Double(f64::NAN)).unwrap(),
                encode_id(&value).unwrap()
            );
        }
        for (double, text) in [
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
        ] {
            assert_eq!(
                encode_id(&Bson::Double(double)).unwrap(),
                encode_id(&decimal(text)).unwrap()
            );
        }
        assert_ne!(encode_id(&decimal("1E-6176")).unwrap(), zero);
        assert_ne!(encode_id(&Bson::Double(f64::from_bits(1))).unwrap(), zero);
        assert_ne!(
            encode_id(&decimal("1E+6111")).unwrap(),
            encode_id(&Bson::Double(f64::INFINITY)).unwrap()
        );
    }
}
