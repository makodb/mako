//! Nonintegral Decimal128 identifiers lie between adjacent floating keys.
//! Compare against the lower double, then record either the short decimal
//! marker or the exact difference in units of the 34-digit coefficient.
use super::{double, integer};
use crate::{
    arithmetic::Decimal,
    error::{Error, Result},
};
use bson::{Bson, Decimal128};
use num_bigint::BigUint;
use std::cmp::Ordering;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Magnitude {
    exponent: i32,
    coefficient: u128,
}

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid Decimal128 record identifier")
}

impl Magnitude {
    fn new(mut coefficient: u128, mut exponent: i32) -> Self {
        debug_assert!(coefficient > 0);
        while coefficient < 10u128.pow(33) && exponent > -6176 {
            coefficient *= 10;
            exponent -= 1;
        }
        if coefficient == 10u128.pow(34) {
            coefficient /= 10;
            exponent += 1;
        }
        Self {
            coefficient,
            exponent,
        }
    }

    fn rounded(parts: (BigUint, i32), digits: usize, upward: bool) -> Result<Self> {
        let (n, exp) = parts;
        let dropped = n.to_str_radix(10).len().saturating_sub(digits);
        let divisor = BigUint::from(10u8).pow(dropped as u32);
        let extra = upward && (&n % &divisor).bits() != 0;
        let coefficient = u128::try_from(n / divisor).map_err(|_| invalid())? + u128::from(extra);
        Ok(Self::new(coefficient, exp + dropped as i32))
    }

    fn difference(self, base: Self) -> Result<u64> {
        let shift = u32::try_from(self.exponent - base.exponent).map_err(|_| invalid())?;
        10u128
            .checked_pow(shift)
            .and_then(|scale| self.coefficient.checked_mul(scale))
            .and_then(|full| full.checked_sub(base.coefficient))
            .and_then(|delta| u64::try_from(delta).ok())
            .ok_or_else(invalid)
    }

    fn raw(self, large: bool, out: &mut Vec<u8>) {
        let bits = ((self.exponent + 6176) as u128) << 113 | self.coefficient;
        out.push(if large { 51 } else { 42 });
        out.extend((bits | (u128::from(large) << 127)).to_be_bytes());
    }

    fn lower_double(self) -> Result<(f64, Ordering)> {
        let mut f = format!("{}e{}", self.coefficient, self.exponent)
            .parse::<f64>()
            .map_err(|_| invalid())?;
        let decimal = Decimal128::from_bytes(
            (((self.exponent + 6176) as u128) << 113 | self.coefficient).to_le_bytes(),
        );
        let cmp = crate::key::compare_numbers(&Bson::Double(f), &Bson::Decimal128(decimal))?;
        if cmp == Ordering::Greater {
            f = f64::from_bits(f.to_bits() - 1);
        }
        Ok((f, cmp))
    }

    // The lower double can lose significant bits below the normal range.
    // Scale in decimal first and round down at each 34-digit operation.
    fn subnormal(self, out: &mut Vec<u8>) -> Result<()> {
        let scaled = Self::rounded(
            (BigUint::from(self.coefficient) << 256usize, self.exponent),
            34,
            false,
        )?;
        let (f, _) = scaled.lower_double()?;
        out.push(42);
        out.extend(((f.to_bits() << 1) + (1 << 62) + 1).to_be_bytes());
        let high = Self::rounded(Decimal::exact_double(f), 34, false)?;
        let factor = Self::rounded(
            Decimal::exact_double(f64::from_bits((1023 - 256) << 52)),
            34,
            false,
        )?;
        let base = Self::rounded(
            (
                BigUint::from(high.coefficient) * factor.coefficient,
                high.exponent + factor.exponent,
            ),
            34,
            false,
        )?;
        out.extend(self.difference(base)?.to_be_bytes());
        Ok(())
    }

    fn append(self, out: &mut Vec<u8>) -> Result<()> {
        let (floor, cmp) = self.lower_double()?;
        if cmp == Ordering::Equal {
            double(floor, out);
            return Ok(());
        }
        if floor == 0.0 || floor == f64::MAX {
            self.raw(floor != 0.0, out);
            return Ok(());
        }
        if floor < f64::MIN_POSITIVE {
            return self.subnormal(out);
        }
        if ((1u64 << 53) as f64..(1u64 << 63) as f64).contains(&floor) {
            // The integer part no longer fits in a double mantissa.
            let unit = 10u128
                .checked_pow((-self.exponent) as u32)
                .ok_or_else(invalid)?;
            let n = self.coefficient / unit;
            integer(n as u64, Some(0.0), out);
            if n < 1 << 55 {
                *out.last_mut().unwrap() |= 3;
            }
            out.extend(((self.coefficient % unit) as u64).to_be_bytes());
            return Ok(());
        }

        let full = Decimal::exact_double(floor);
        let marker = if floor.to_bits() < 0x3000_0000_0000_0000 || floor >= (1u64 << 63) as f64 {
            1
        } else {
            match self.cmp(&Self::rounded(full.clone(), 15, true)?) {
                Ordering::Less => 1,
                Ordering::Equal => 2,
                Ordering::Greater => 3,
            }
        };
        if floor.fract() == 0.0 && floor < (1u64 << 63) as f64 {
            integer(floor as u64, Some(0.0), out);
        } else {
            double(floor, out);
        }
        *out.last_mut().unwrap() |= marker;
        if marker != 2 {
            let base = Self::rounded(full, 34, true)?;
            out.extend(self.difference(base)?.to_be_bytes());
        }
        Ok(())
    }
}

pub(super) fn encode(v: &Decimal128, out: &mut Vec<u8>) -> Result<bool> {
    match Decimal::decode(v) {
        Decimal::Nan { .. } => {
            double(f64::NAN, out);
            Ok(false)
        }
        Decimal::Infinity(negative) => {
            double(f64::INFINITY, out);
            Ok(negative)
        }
        Decimal::Finite {
            negative,
            coefficient,
            exponent,
        } => {
            let value = u128::try_from(coefficient).map_err(|_| invalid())?;
            if value == 0 {
                double(0.0, out);
                return Ok(false);
            }
            Magnitude::new(value, exponent).append(out)?;
            Ok(negative)
        }
    }
}
