//! Decimal quantization shared by directed rounding, round and truncation.
use super::{as_double, power, Decimal};
use crate::{
    error::{Error, Result},
    key,
};
use bson::Bson;
use num_bigint::BigUint;

#[derive(Clone, Copy)]
pub(crate) enum Rounding {
    Ceil,
    Floor,
    Even,
    Zero,
}

pub(crate) fn round_number(
    value: &Bson,
    place: i32,
    truncate: bool,
    classic: bool,
) -> Result<Bson> {
    if place >= 0 && matches!(value, Bson::Int32(_) | Bson::Int64(_)) {
        return Ok(value.clone());
    }
    let decimal = match value {
        Bson::Double(value) if value.is_finite() && *value != 0.0 => Decimal::double(*value, 34),
        value => Decimal::from_bson(value),
    };
    if matches!(decimal, Decimal::Infinity(_)) {
        return Ok(value.clone());
    }
    let result = Bson::Decimal128(
        decimal
            .quantize(
                -place,
                if truncate {
                    Rounding::Zero
                } else {
                    Rounding::Even
                },
            )
            .encode(),
    );
    match value {
        Bson::Decimal128(_) => Ok(result),
        Bson::Double(_) => Ok(Bson::Double(as_double(&result).unwrap())),
        Bson::Int32(_) | Bson::Int64(_) => {
            let integer = key::numeric_integer(&result)?.ok_or_else(|| {
                let (code, name) = if classic {
                    (51080, "Location51080")
                } else {
                    (5155302, "Location5155302")
                };
                Error::new(code, name, "rounded integer is outside the 64-bit range")
            })?;
            // The pinned reference promotes only an overflowing upper bound.
            // Negative Int32 results below the lower bound wrap after rounding.
            if matches!(value, Bson::Int64(_)) || integer > i64::from(i32::MAX) {
                Ok(Bson::Int64(integer))
            } else {
                Ok(Bson::Int32(integer as i32))
            }
        }
        _ => unreachable!("rounding input was validated"),
    }
}

impl Decimal {
    pub(super) fn quantize(self, target: i32, rounding: Rounding) -> Self {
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
                exponent: target,
            };
        }
        let digits = coefficient.to_str_radix(10).len() as i32;
        let shift = exponent - target;
        if shift >= 0 {
            if digits + shift > 34 {
                if matches!(rounding, Rounding::Even | Rounding::Zero) {
                    // A nonzero quantize reference lets round/trunc retain the
                    // normalized input when finer precision cannot fit.
                    let padding = (34 - digits).min(exponent + 6176);
                    return Self::Finite {
                        negative,
                        coefficient: coefficient * power(padding),
                        exponent: exponent - padding,
                    };
                }
                return invalid;
            }
            coefficient *= power(shift);
        } else {
            let (quotient, remainder, divisor) = if -shift > digits {
                // Once all significant digits are below the rounding position,
                // the remainder is nonzero and strictly less than one half.
                (BigUint::from(0u8), BigUint::from(1u8), BigUint::from(10u8))
            } else {
                let divisor = power(-shift);
                (&coefficient / &divisor, &coefficient % &divisor, divisor)
            };
            let increment = match rounding {
                Rounding::Ceil => !negative && remainder != BigUint::from(0u8),
                Rounding::Floor => negative && remainder != BigUint::from(0u8),
                Rounding::Zero => false,
                Rounding::Even => {
                    let twice = remainder << 1usize;
                    twice > divisor || (twice == divisor && quotient.bit(0))
                }
            };
            coefficient = quotient;
            if increment {
                coefficient += 1u8;
            }
            if coefficient >= power(34) {
                return invalid;
            }
        }
        Self::Finite {
            negative,
            coefficient,
            exponent: target,
        }
    }
}
