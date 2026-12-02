//! Unary arithmetic preserves BSON widths and decimal quantization behavior.
use super::{power, Decimal};
use crate::error::{Error, Result};
use bson::{Bson, Decimal128};
use num_bigint::BigUint;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unary {
    Abs,
    Ceil,
    Floor,
}

impl Unary {
    pub fn apply(self, value: &Bson, classic: bool) -> Result<Bson> {
        Ok(match value {
            Bson::Int32(value) if self == Self::Abs => {
                let value = i64::from(*value).abs();
                i32::try_from(value).map_or(Bson::Int64(value), Bson::Int32)
            }
            Bson::Int64(value) if self == Self::Abs => {
                let (code, name) = if classic {
                    (28680, "Location28680")
                } else {
                    (7157701, "Location7157701")
                };
                Bson::Int64(
                    value.checked_abs().ok_or_else(|| {
                        Error::new(code, name, "can't take $abs of long long min")
                    })?,
                )
            }
            Bson::Int32(_) | Bson::Int64(_) => value.clone(),
            Bson::Double(value) => Bson::Double(match self {
                Self::Abs => f64::from_bits(value.to_bits() & !(1u64 << 63)),
                _ if value.is_nan() => f64::from_bits(value.to_bits() | (1u64 << 51)),
                Self::Ceil => value.ceil(),
                Self::Floor => value.floor(),
            }),
            Bson::Decimal128(value) => Bson::Decimal128(if self == Self::Abs {
                // Absolute value changes only the sign, even for signaling NaNs
                // and noncanonical encodings. Decoding would lose those bits.
                let bits = u128::from_le_bytes(value.bytes()) & !(1u128 << 127);
                Decimal128::from_bytes(bits.to_le_bytes())
            } else {
                Decimal::decode(value)
                    .quantize_integer(self == Self::Ceil)
                    .encode()
            }),
            _ => unreachable!("unary arithmetic operands were validated"),
        })
    }
}

impl Decimal {
    fn quantize_integer(self, upward: bool) -> Self {
        let invalid = Self::Nan {
            negative: false,
            payload: 0,
        };
        let Self::Finite {
            negative,
            mut coefficient,
            exponent,
        } = self
        else {
            return if matches!(self, Self::Infinity(_)) {
                invalid
            } else {
                self
            };
        };
        if coefficient == BigUint::from(0u8) {
            return Self::Finite {
                negative,
                coefficient,
                exponent: 0,
            };
        }
        let digits = coefficient.to_str_radix(10).len() as i32;
        if exponent >= 0 {
            if digits + exponent > 34 {
                return invalid;
            }
            coefficient *= power(exponent);
        } else {
            let remainder = if -exponent >= digits {
                coefficient = BigUint::from(0u8);
                true
            } else {
                let divisor = power(-exponent);
                let remainder = &coefficient % &divisor != BigUint::from(0u8);
                coefficient /= divisor;
                remainder
            };
            if remainder && upward != negative {
                coefficient += 1u8;
            }
        }
        Self::Finite {
            negative,
            coefficient,
            exponent: 0,
        }
    }
}
