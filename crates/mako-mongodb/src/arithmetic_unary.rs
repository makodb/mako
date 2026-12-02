//! Unary arithmetic preserves BSON widths and decimal quantization behavior.
use super::{Decimal, Rounding};
use crate::error::{Error, Result};
use bson::{Bson, Decimal128};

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
                    .quantize(
                        0,
                        if self == Self::Ceil {
                            Rounding::Ceil
                        } else {
                            Rounding::Floor
                        },
                    )
                    .encode()
            }),
            _ => unreachable!("unary arithmetic operands were validated"),
        })
    }
}
