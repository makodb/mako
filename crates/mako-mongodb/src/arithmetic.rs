//! Numeric update arithmetic with BSON type promotion and decimal rounding.
use crate::{
    error::{Error, Result},
    key::compare_numbers,
};
use bson::{Bson, Decimal128};
use num_bigint::{BigInt, BigUint, Sign};
use std::cmp::Ordering;

#[path = "arithmetic_numeric.rs"]
mod numeric;
#[path = "arithmetic_sum.rs"]
mod sum;
pub(crate) use numeric::as_double;
pub(crate) use sum::Sum;

#[path = "arithmetic_window_sum.rs"]
mod window_sum;
pub(crate) use window_sum::{nonfinite, WindowSum};

#[path = "arithmetic_stddev.rs"]
mod stddev;
pub(crate) use stddev::StdDev;

#[path = "arithmetic_moving_average.rs"]
mod moving_average;
pub(crate) use moving_average::MovingAverage;

#[path = "arithmetic_expression.rs"]
mod expression;
pub(crate) use expression::Total;

#[path = "arithmetic_round.rs"]
mod rounding;
pub(crate) use rounding::{round_number, Rounding};

#[path = "arithmetic_unary.rs"]
mod unary;
pub(crate) use unary::Unary;

#[path = "arithmetic_binary.rs"]
mod binary;
pub(crate) use binary::Binary;

#[path = "arithmetic_logarithm.rs"]
mod logarithm;

#[path = "arithmetic_exponential.rs"]
mod exponential;

#[path = "arithmetic_trigonometric.rs"]
mod trigonometric;
pub(crate) use trigonometric::{
    parse_trigonometric, trigonometric_bounded, trigonometric_name, Trigonometric,
};

pub(crate) fn cast_decimal(value: &Bson) -> Decimal128 {
    Decimal::from_bson(value).encode()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arithmetic {
    Add,
    Multiply,
}

pub(crate) fn validate(value: &Bson) -> Result<()> {
    if matches!(
        value,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    ) {
        Ok(())
    } else {
        Err(Error::new(
            14,
            "TypeMismatch",
            "arithmetic update requires a numeric value",
        ))
    }
}

impl Arithmetic {
    pub fn expression_type_error(self, kind: &str) -> Error {
        let requirement = match self {
            Self::Add => "$add only supports numeric or date types",
            Self::Multiply => "$multiply only supports numeric types",
        };
        Error::new(14, "TypeMismatch", format!("{requirement}, not {kind}"))
    }

    /// The flag records a semantic change even when the resulting bytes are
    /// identical, as happens with NaN. Ordinary no-ops keep the original bytes.
    pub fn apply(self, operand: &Bson, previous: Option<&Bson>) -> Result<(Bson, bool)> {
        let Some(previous) = previous else {
            return Ok((
                match self {
                    Self::Add => operand.clone(),
                    Self::Multiply => self.calculate(operand, &Bson::Int32(0))?,
                },
                false,
            ));
        };
        validate(previous)?;
        let result = self.calculate(operand, previous)?;
        let nan = is_nan(&result);
        if !nan
            && result.element_type() == previous.element_type()
            && compare_numbers(&result, previous)? == Ordering::Equal
        {
            Ok((previous.clone(), false))
        } else {
            Ok((result, nan))
        }
    }

    fn calculate(self, left: &Bson, right: &Bson) -> Result<Bson> {
        if matches!(left, Bson::Decimal128(_)) || matches!(right, Bson::Decimal128(_)) {
            return Ok(Bson::Decimal128(
                Decimal::calculate(Decimal::from_bson(left), Decimal::from_bson(right), self)
                    .encode(),
            ));
        }
        if matches!(left, Bson::Double(_)) || matches!(right, Bson::Double(_)) {
            let double = |value: &Bson| match value {
                Bson::Double(value) => *value,
                Bson::Int32(value) => f64::from(*value),
                Bson::Int64(value) => *value as f64,
                _ => unreachable!(),
            };
            let (left, right) = (double(left), double(right));
            // Choose the operand's payload first and quiet signaling NaNs.
            // Rust floating-point arithmetic alone does not promise a payload
            // or sign across optimization levels and processor architectures.
            if left.is_nan() || right.is_nan() {
                let nan = if left.is_nan() { left } else { right };
                return Ok(Bson::Double(f64::from_bits(nan.to_bits() | (1u64 << 51))));
            }
            let value = match self {
                Self::Add => left + right,
                Self::Multiply => left * right,
            };
            return Ok(Bson::Double(if value.is_nan() {
                f64::from_bits(0xfff8_0000_0000_0000)
            } else {
                value
            }));
        }
        let integer = |value: &Bson| match value {
            Bson::Int32(value) => i64::from(*value),
            Bson::Int64(value) => *value,
            _ => unreachable!(),
        };
        let value = match self {
            Self::Add => integer(left).checked_add(integer(right)),
            Self::Multiply => integer(left).checked_mul(integer(right)),
        }
        .ok_or_else(|| Error::bad_value("integer arithmetic update overflow"))?;
        if matches!((left, right), (Bson::Int32(_), Bson::Int32(_))) {
            if let Ok(value) = i32::try_from(value) {
                return Ok(Bson::Int32(value));
            }
        }
        Ok(Bson::Int64(value))
    }
}

fn is_nan(value: &Bson) -> bool {
    match value {
        Bson::Double(value) => value.is_nan(),
        Bson::Decimal128(value) => u128::from_le_bytes(value.bytes()) >> 122 & 31 == 31,
        _ => false,
    }
}

#[derive(Clone)]
pub(crate) enum Decimal {
    Finite {
        negative: bool,
        coefficient: BigUint,
        exponent: i32,
    },
    Infinity(bool),
    Nan {
        negative: bool,
        payload: u128,
    },
}

impl Decimal {
    fn from_bson(value: &Bson) -> Self {
        match value {
            Bson::Decimal128(value) => Self::decode(value),
            Bson::Int32(value) => Self::integer(i64::from(*value)),
            Bson::Int64(value) => Self::integer(*value),
            Bson::Double(value) => {
                if value.is_nan() {
                    let payload = u128::from(value.to_bits() & ((1u64 << 51) - 1)) << 59;
                    Self::Nan {
                        negative: value.is_sign_negative(),
                        payload: if payload < 10u128.pow(33) { payload } else { 0 },
                    }
                } else if value.is_infinite() {
                    Self::Infinity(value.is_sign_negative())
                } else if *value == 0.0 {
                    Self::Finite {
                        negative: value.is_sign_negative(),
                        coefficient: BigUint::from(0u8),
                        exponent: 0,
                    }
                } else {
                    Self::double(*value, 15)
                }
            }
            _ => unreachable!(),
        }
    }

    pub(crate) fn exact_double(value: f64) -> (BigUint, i32) {
        let bits = value.to_bits();
        let binary_exponent = ((bits >> 52) & 0x7ff) as i32;
        let mantissa =
            (bits & ((1u64 << 52) - 1)) | if binary_exponent == 0 { 0 } else { 1u64 << 52 };
        let binary_exponent = if binary_exponent == 0 {
            -1074
        } else {
            binary_exponent - 1023 - 52
        };
        if binary_exponent >= 0 {
            (BigUint::from(mantissa) << binary_exponent as usize, 0)
        } else {
            (
                BigUint::from(mantissa) * BigUint::from(5u8).pow((-binary_exponent) as u32),
                binary_exponent,
            )
        }
    }

    fn double(value: f64, precision: i32) -> Self {
        let (coefficient, exponent) = Self::exact_double(value);
        if precision == 34 {
            let mut coefficient = coefficient;
            let mut exponent = exponent;
            while exponent < 0 && &coefficient % 10u8 == BigUint::from(0u8) {
                coefficient /= 10u8;
                exponent += 1;
            }
            return Self::rounded(value.is_sign_negative(), coefficient, exponent);
        }
        // Convert the exact binary value to Decimal128 first, then quantize
        // to the requested precision. Both rounds use ties-to-even.
        let Self::Finite {
            negative,
            mut coefficient,
            mut exponent,
        } = Self::rounded(value.is_sign_negative(), coefficient, exponent)
        else {
            unreachable!()
        };
        let discarded = coefficient.to_str_radix(10).len() as i32 - precision;
        if discarded > 0 {
            coefficient = round(coefficient, discarded);
        } else {
            coefficient *= power(-discarded);
        }
        exponent += discarded;
        if coefficient >= power(precision) {
            coefficient /= 10u8;
            exponent += 1;
        }
        Self::Finite {
            negative,
            coefficient,
            exponent,
        }
    }

    fn integer(value: i64) -> Self {
        Self::Finite {
            negative: value < 0,
            coefficient: BigUint::from(value.unsigned_abs()),
            exponent: 0,
        }
    }

    pub(crate) fn decode(value: &Decimal128) -> Self {
        let bits = u128::from_le_bytes(value.bytes());
        let negative = bits >> 127 != 0;
        if bits >> 122 & 31 == 31 {
            let payload = bits & ((1u128 << 110) - 1);
            return Self::Nan {
                negative,
                payload: if payload < 10u128.pow(33) { payload } else { 0 },
            };
        }
        if bits >> 123 & 15 == 15 {
            return Self::Infinity(negative);
        }
        let (coefficient, exponent) = if bits >> 125 & 3 == 3 {
            // Every coefficient in this alternate BID layout is noncanonical.
            (0, ((bits >> 111) & 0x3fff) as i32 - 6176)
        } else {
            let coefficient = bits & ((1u128 << 113) - 1);
            (
                if coefficient < 10u128.pow(34) {
                    coefficient
                } else {
                    0
                },
                ((bits >> 113) & 0x3fff) as i32 - 6176,
            )
        };
        Self::Finite {
            negative,
            coefficient: coefficient.into(),
            exponent,
        }
    }

    fn calculate(left: Self, right: Self, operation: Arithmetic) -> Self {
        use Decimal::*;
        match (left, right) {
            (value @ Nan { .. }, _) | (_, value @ Nan { .. }) => value,
            (Infinity(left), Infinity(right)) => match operation {
                Arithmetic::Add if left != right => Nan {
                    negative: false,
                    payload: 0,
                },
                Arithmetic::Add => Infinity(left),
                Arithmetic::Multiply => Infinity(left ^ right),
            },
            (
                Infinity(sign),
                Finite {
                    negative,
                    coefficient,
                    ..
                },
            )
            | (
                Finite {
                    negative,
                    coefficient,
                    ..
                },
                Infinity(sign),
            ) => match operation {
                Arithmetic::Add => Infinity(sign),
                Arithmetic::Multiply if coefficient == BigUint::from(0u8) => Nan {
                    negative: false,
                    payload: 0,
                },
                Arithmetic::Multiply => Infinity(sign ^ negative),
            },
            (
                Finite {
                    negative: left_sign,
                    coefficient: left,
                    exponent: left_exp,
                },
                Finite {
                    negative: right_sign,
                    coefficient: right,
                    exponent: right_exp,
                },
            ) => match operation {
                Arithmetic::Multiply => {
                    Self::rounded(left_sign ^ right_sign, left * right, left_exp + right_exp)
                }
                Arithmetic::Add => {
                    let exponent = left_exp.min(right_exp);
                    let left = BigInt::from_biguint(
                        if left_sign { Sign::Minus } else { Sign::Plus },
                        left * power(left_exp - exponent),
                    );
                    let right = BigInt::from_biguint(
                        if right_sign { Sign::Minus } else { Sign::Plus },
                        right * power(right_exp - exponent),
                    );
                    let sum = left + right;
                    let negative = sum.sign() == Sign::Minus
                        || (sum.sign() == Sign::NoSign && left_sign && right_sign);
                    Self::rounded(negative, sum.magnitude().clone(), exponent)
                }
            },
        }
    }

    fn rounded(negative: bool, mut coefficient: BigUint, mut exponent: i32) -> Self {
        let digits = coefficient.to_str_radix(10).len() as i32;
        let discarded = (digits - 34).max(-6176 - exponent).max(0);
        if discarded > 0 {
            coefficient = round(coefficient, discarded);
            exponent += discarded;
        }
        if coefficient >= power(34) {
            coefficient /= 10u8;
            exponent += 1;
        }
        if coefficient == BigUint::from(0u8) {
            exponent = exponent.clamp(-6176, 6111);
        } else if exponent > 6111 {
            let digits = coefficient.to_str_radix(10).len() as i32;
            if exponent - 6111 > 34 - digits {
                return Self::Infinity(negative);
            }
            coefficient *= power(exponent - 6111);
            exponent = 6111;
        }
        Self::Finite {
            negative,
            coefficient,
            exponent,
        }
    }

    fn encode(self) -> Decimal128 {
        let bits = match self {
            Self::Nan { negative, payload } => {
                (u128::from(negative) << 127) | (31u128 << 122) | payload
            }
            Self::Infinity(negative) => (u128::from(negative) << 127) | (30u128 << 122),
            Self::Finite {
                negative,
                coefficient,
                exponent,
            } => {
                let digits = coefficient.to_u64_digits();
                let coefficient = u128::from(digits.first().copied().unwrap_or(0))
                    | (u128::from(digits.get(1).copied().unwrap_or(0)) << 64);
                (u128::from(negative) << 127) | (((exponent + 6176) as u128) << 113) | coefficient
            }
        };
        Decimal128::from_bytes(bits.to_le_bytes())
    }
}

fn power(exponent: i32) -> BigUint {
    debug_assert!(exponent >= 0);
    BigUint::from(10u8).pow(exponent as u32)
}

fn round(mut coefficient: BigUint, discarded: i32) -> BigUint {
    let divisor = power(discarded);
    let twice_remainder = (&coefficient % &divisor) << 1usize;
    coefficient /= &divisor;
    if twice_remainder > divisor || (twice_remainder == divisor && coefficient.bit(0)) {
        coefficient += 1u8;
    }
    coefficient
}
