//! Exponentials preserve decimal cohorts and integer power widths.
use super::{as_double, Decimal};
use crate::error::{Error, Result};
use bson::{Bson, Decimal128};
use num_bigint::BigUint;

pub(super) fn natural(value: &Bson) -> Bson {
    match value {
        Bson::Decimal128(value) => Bson::Decimal128(Decimal128::from_bytes(
            mako_mongodb_decimal::exp(value.bytes()),
        )),
        value => Bson::Double(
            as_double(value)
                .expect("validated exponential operand")
                .exp(),
        ),
    }
}

fn zero(value: &Decimal) -> bool {
    matches!(value, Decimal::Finite { coefficient, .. } if *coefficient == BigUint::from(0u8))
}

fn negative(value: &Decimal, classic: bool) -> bool {
    match value {
        Decimal::Finite {
            negative,
            coefficient,
            ..
        } => *negative && (classic || *coefficient != BigUint::from(0u8)),
        Decimal::Infinity(negative) => *negative,
        Decimal::Nan { negative, .. } => classic && *negative,
    }
}

fn domain_error(classic: bool) -> Error {
    if classic {
        Error::new(
            28764,
            "Location28764",
            "$pow cannot take a base of 0 and a negative exponent",
        )
    } else {
        Error::new(
            5154201,
            "Location5154201",
            "$pow cannot raise 0 to a negative exponent",
        )
    }
}

pub(super) fn power(base: &Bson, exponent: &Bson, classic: bool) -> Result<Bson> {
    if matches!(base, Bson::Decimal128(_)) || matches!(exponent, Bson::Decimal128(_)) {
        let decimal_base = Decimal::from_bson(base);
        let decimal_exponent = Decimal::from_bson(exponent);
        if zero(&decimal_base) && negative(&decimal_exponent, classic) {
            return Err(domain_error(classic));
        }
        // The library must see signaling NaNs before applying identities such
        // as a zero exponent. Decoding and re-encoding would quiet them early.
        let bytes = |value: &Bson, converted: Decimal| match value {
            Bson::Decimal128(value) => value.bytes(),
            _ => converted.encode().bytes(),
        };
        return Ok(Bson::Decimal128(Decimal128::from_bytes(
            mako_mongodb_decimal::pow(bytes(base, decimal_base), bytes(exponent, decimal_exponent)),
        )));
    }
    let base_double = as_double(base).expect("validated power base");
    let exponent_double = as_double(exponent).expect("validated power exponent");
    if base_double == 0.0 && exponent_double < 0.0 {
        return Err(domain_error(classic));
    }
    if matches!(base, Bson::Double(_)) || matches!(exponent, Bson::Double(_)) {
        return Ok(Bson::Double(base_double.powf(exponent_double)));
    }
    let integer = |value: &Bson| match value {
        Bson::Int32(value) => i64::from(*value),
        Bson::Int64(value) => *value,
        _ => unreachable!("power operands were validated"),
    };
    let integer_base = integer(base);
    let integer_exponent = integer(exponent);
    let result = match integer_base {
        0 => Some(i64::from(integer_exponent == 0)),
        1 => Some(1),
        -1 => Some(if integer_exponent & 1 == 0 { 1 } else { -1 }),
        value => u32::try_from(integer_exponent)
            .ok()
            .and_then(|exponent| value.checked_pow(exponent)),
    };
    let Some(result) = result else {
        return Ok(Bson::Double(base_double.powf(exponent_double)));
    };
    if matches!((base, exponent), (Bson::Int32(_), Bson::Int32(_))) {
        if let Ok(result) = i32::try_from(result) {
            return Ok(Bson::Int32(result));
        }
    }
    Ok(Bson::Int64(result))
}
