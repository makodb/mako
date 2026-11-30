//! Equality keys for document identifiers. These bytes do not encode sort order.
use crate::error::{Error, Result};
use bson::{doc, Bson, Decimal128};

pub(crate) fn encode_id(id: &Bson) -> Result<Vec<u8>> {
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
        Bson::String(_)
        | Bson::ObjectId(_)
        | Bson::Null
        | Bson::Boolean(_)
        | Bson::DateTime(_)
        | Bson::Timestamp(_)
        | Bson::Binary(_)
        | Bson::MinKey
        | Bson::MaxKey => bson_key(id.clone()),
        Bson::Array(_) | Bson::RegularExpression(_) | Bson::Undefined => Err(Error::bad_value(
            "_id cannot be an array, regular expression or undefined",
        )),
        _ => Err(Error::unsupported(
            "this _id BSON type is not implemented yet",
        )),
    }
}

fn bson_key(value: Bson) -> Result<Vec<u8>> {
    bson::to_vec(&doc! { "": value }).map_err(|error| Error::bad_value(error.to_string()))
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
