//! Subtraction and division retain BSON numeric types and decimal exponents.
use super::{as_double, expression::date_integer, Arithmetic, Decimal};
use crate::error::{Error, Result};
use bson::Bson;
use num_bigint::BigUint;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Binary {
    Subtract,
    Divide,
    Modulo,
    Log,
    Pow,
    Atan2,
}

impl Binary {
    pub fn apply(self, left: &Bson, right: &Bson, classic: bool) -> Result<Bson> {
        if self == Self::Atan2 {
            return Ok(super::trigonometric::atan2(left, right));
        }
        if self == Self::Pow {
            return super::exponential::power(left, right, classic);
        }
        if self == Self::Log {
            return super::logarithm::binary(left, right);
        }
        if self == Self::Subtract {
            if let Bson::DateTime(left) = left {
                let left = left.timestamp_millis();
                if let Bson::DateTime(right) = right {
                    let right = right.timestamp_millis();
                    return Ok(Bson::Int64(if classic {
                        left.wrapping_sub(right)
                    } else {
                        left.checked_sub(right).ok_or_else(date_overflow)?
                    }));
                }
                return Ok(Bson::DateTime(bson::DateTime::from_millis(
                    left.checked_sub(date_integer(right)?)
                        .ok_or_else(date_overflow)?,
                )));
            }
        }
        if matches!(left, Bson::Decimal128(_)) || matches!(right, Bson::Decimal128(_)) {
            let left = Decimal::from_bson(left);
            let right = Decimal::from_bson(right);
            let value = match self {
                Self::Subtract => left.subtract(right),
                Self::Log | Self::Pow | Self::Atan2 => {
                    unreachable!("nonlinear arithmetic is evaluated separately")
                }
                Self::Divide | Self::Modulo => {
                    if matches!(&right, Decimal::Finite { coefficient, .. } if *coefficient == BigUint::from(0u8))
                    {
                        return Err(self.zero_divisor(classic, true));
                    }
                    if self == Self::Divide {
                        left.divide(right)
                    } else {
                        left.modulo(right)
                    }
                }
            };
            return Ok(Bson::Decimal128(value.encode()));
        }
        if self == Self::Divide
            || matches!(left, Bson::Double(_))
            || matches!(right, Bson::Double(_))
        {
            let left = as_double(left).unwrap();
            let right = as_double(right).unwrap();
            if self != Self::Subtract && right == 0.0 {
                return Err(self.zero_divisor(classic, false));
            }
            return Ok(Bson::Double(self.floating(left, right)));
        }
        let integer = |value: &Bson| match value {
            Bson::Int32(value) => i64::from(*value),
            Bson::Int64(value) => *value,
            _ => unreachable!("binary arithmetic operands were validated"),
        };
        if self == Self::Modulo && integer(right) == 0 {
            return Err(self.zero_divisor(classic, false));
        }
        let value = if self == Self::Modulo {
            Some(integer(left).checked_rem(integer(right)).unwrap_or(0))
        } else {
            integer(left).checked_sub(integer(right))
        };
        let Some(value) = value else {
            return Ok(Bson::Double(
                self.floating(integer(left) as f64, integer(right) as f64),
            ));
        };
        if matches!((left, right), (Bson::Int32(_), Bson::Int32(_))) {
            if let Ok(value) = i32::try_from(value) {
                return Ok(Bson::Int32(value));
            }
        }
        Ok(Bson::Int64(value))
    }

    fn floating(self, left: f64, right: f64) -> f64 {
        if left.is_nan() || right.is_nan() {
            let value = if left.is_nan() { left } else { right };
            return f64::from_bits(value.to_bits() | (1u64 << 51));
        }
        let value = match self {
            Self::Subtract => left - right,
            Self::Divide => left / right,
            Self::Modulo => left % right,
            Self::Log | Self::Pow | Self::Atan2 => {
                unreachable!("nonlinear arithmetic is evaluated separately")
            }
        };
        if value.is_nan() {
            f64::from_bits(0xfff8_0000_0000_0000)
        } else {
            value
        }
    }

    fn zero_divisor(self, classic: bool, decimal: bool) -> Error {
        if self == Self::Divide {
            return zero_divisor(classic);
        }
        let (code, name) = if !classic {
            (4848403, "Location4848403")
        } else if decimal {
            (5733415, "Location5733415")
        } else {
            (16610, "Location16610")
        };
        Error::new(code, name, "can't $mod by zero")
    }
}

fn date_overflow() -> Error {
    Error::new(15, "Overflow", "date overflow")
}

fn zero_divisor(classic: bool) -> Error {
    if classic {
        Error::bad_value("can't $divide by zero")
    } else {
        Error::new(4848401, "Location4848401", "can't $divide by zero")
    }
}

impl Decimal {
    fn modulo(self, right: Self) -> Self {
        use Decimal::*;
        match (self, right) {
            (value @ Nan { .. }, _) | (_, value @ Nan { .. }) => value,
            (Infinity(_), _) => Nan {
                negative: false,
                payload: 0,
            },
            (value, Infinity(_)) => value,
            (
                Finite {
                    negative,
                    coefficient: left,
                    exponent: left_exp,
                },
                Finite {
                    coefficient: right,
                    exponent: right_exp,
                    ..
                },
            ) => {
                let exponent = left_exp.min(right_exp);
                let numerator = left * super::power(left_exp - exponent);
                let divisor = right * super::power(right_exp - exponent);
                Self::rounded(negative, numerator % divisor, exponent)
            }
        }
    }

    pub(super) fn subtract(self, mut right: Self) -> Self {
        // Negating a NaN would change the propagated operand's sign.
        match (&self, &right) {
            (Self::Nan { .. }, _) => return self,
            (_, Self::Nan { .. }) => return right,
            _ => (),
        }
        match &mut right {
            Self::Finite { negative, .. } | Self::Infinity(negative) => *negative = !*negative,
            Self::Nan { .. } => unreachable!(),
        }
        Self::calculate(self, right, Arithmetic::Add)
    }

    pub(super) fn divide(self, right: Self) -> Self {
        use Decimal::*;
        match (self, right) {
            (value @ Nan { .. }, _) | (_, value @ Nan { .. }) => value,
            (Infinity(_), Infinity(_)) => Nan {
                negative: false,
                payload: 0,
            },
            (
                Infinity(left),
                Finite {
                    negative: right, ..
                },
            ) => Infinity(left ^ right),
            (Finite { negative: left, .. }, Infinity(right)) => Finite {
                negative: left ^ right,
                coefficient: BigUint::from(0u8),
                exponent: -6176,
            },
            (
                Finite {
                    negative: left_sign,
                    coefficient,
                    exponent: left_exp,
                },
                Finite {
                    negative: right_sign,
                    coefficient: divisor,
                    exponent: right_exp,
                },
            ) => Self::quotient(
                left_sign ^ right_sign,
                coefficient,
                divisor,
                left_exp - right_exp,
            ),
        }
    }

    pub(super) fn quotient(
        negative: bool,
        coefficient: BigUint,
        divisor: BigUint,
        exponent: i32,
    ) -> Self {
        if &coefficient % &divisor == BigUint::from(0u8) {
            return Self::rounded(negative, coefficient / divisor, exponent);
        }
        let digits = coefficient.to_str_radix(10).len() as i32;
        let denominator_digits = divisor.to_str_radix(10).len() as i32;
        let mut scale = (34 + denominator_digits - digits).max(0);
        let mut numerator = coefficient * super::power(scale);
        if &numerator / &divisor < super::power(33) {
            numerator *= 10u8;
            scale += 1;
        }
        if &numerator / &divisor >= super::power(34) {
            numerator /= 10u8;
            scale -= 1;
        }
        // Round once at the final exponent, including decimal subnormals.
        let discarded = (-6176 - (exponent - scale)).max(0);
        let denominator = divisor * super::power(discarded);
        let remainder = &numerator % &denominator;
        let mut quotient = &numerator / &denominator;
        let twice = &remainder << 1usize;
        if twice > denominator || (twice == denominator && quotient.bit(0)) {
            quotient += 1u8;
        }
        let mut result_exponent = exponent - scale + discarded;
        if remainder == BigUint::from(0u8) {
            while result_exponent < exponent && &quotient % 10u8 == BigUint::from(0u8) {
                quotient /= 10u8;
                result_exponent += 1;
            }
        }
        Self::rounded(negative, quotient, result_exponent)
    }
}
