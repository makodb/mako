//! Unary arithmetic preserves BSON widths and decimal quantization behavior.
use super::{Decimal, Rounding};
use crate::error::{Error, Result};
use bson::{Bson, Decimal128};
use num_bigint::BigUint;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unary {
    Abs,
    Ceil,
    Floor,
    Sqrt,
    Ln,
    Log10,
    Exp,
    Trigonometric(super::Trigonometric),
}

impl Unary {
    pub fn apply(self, value: &Bson, classic: bool) -> Result<Bson> {
        if let Self::Trigonometric(operation) = self {
            return super::trigonometric::unary(operation, value, classic);
        }
        if self == Self::Exp {
            return Ok(super::exponential::natural(value));
        }
        if matches!(self, Self::Ln | Self::Log10) {
            return super::logarithm::unary(value, self == Self::Log10, classic);
        }
        if self == Self::Sqrt {
            return square_root(value, classic);
        }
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
                Self::Sqrt | Self::Ln | Self::Log10 | Self::Exp | Self::Trigonometric(_) => {
                    unreachable!("nonlinear arithmetic is evaluated separately")
                }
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

fn square_root(value: &Bson, classic: bool) -> Result<Bson> {
    let domain_error = || {
        let (code, name) = if classic {
            (28714, "Location28714")
        } else {
            (7157710, "Location7157710")
        };
        Error::new(
            code,
            name,
            "$sqrt's argument must be greater than or equal to 0",
        )
    };
    let Bson::Decimal128(value) = value else {
        let value = super::as_double(value).expect("validated numeric operand");
        if value < 0.0 {
            return Err(domain_error());
        }
        return Ok(Bson::Double(value.sqrt()));
    };
    let value = match Decimal::decode(value) {
        Decimal::Infinity(true) => return Err(domain_error()),
        value @ (Decimal::Infinity(false) | Decimal::Nan { .. }) => value,
        Decimal::Finite {
            negative,
            mut coefficient,
            exponent,
        } => {
            if negative && coefficient != BigUint::from(0u8) {
                return Err(domain_error());
            }
            if exponent.rem_euclid(2) != 0 {
                coefficient *= 10u8;
            }
            let exponent = exponent.div_euclid(2);
            let root = coefficient.sqrt();
            if &root * &root == coefficient {
                Decimal::Finite {
                    negative,
                    coefficient: root,
                    exponent,
                }
            } else {
                // Scale the radicand by an even power so the integer root
                // has 34 digits. Compare its exact squared midpoint to round
                // once, without an intermediate binary floating-point value.
                let padding = 34 - root.to_str_radix(10).len() as i32;
                let scaled = coefficient * super::power(padding * 2);
                let mut root = scaled.sqrt();
                let midpoint = (&root << 1usize) + 1u8;
                if (&scaled << 2usize) > &midpoint * &midpoint {
                    root += 1u8;
                }
                Decimal::rounded(false, root, exponent - padding)
            }
        }
    };
    Ok(Bson::Decimal128(value.encode()))
}
