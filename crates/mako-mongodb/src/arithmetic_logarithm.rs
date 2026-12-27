//! Decimal logarithms retain the pinned library's rounding and output cohorts.
use super::{as_double, Decimal};
use crate::{
    error::{Error, Result},
    key::compare_numbers,
};
use bson::{Bson, Decimal128};
use num_bigint::BigUint;
use std::cmp::Ordering;

fn positive(value: &Decimal) -> bool {
    match value {
        Decimal::Finite {
            negative,
            coefficient,
            ..
        } => !negative && *coefficient != BigUint::from(0u8),
        Decimal::Infinity(negative) => !negative,
        Decimal::Nan { .. } => false,
    }
}

pub(super) fn unary(value: &Bson, base10: bool, classic: bool) -> Result<Bson> {
    if let Bson::Decimal128(decimal) = value {
        if positive(&Decimal::decode(decimal)) {
            let bytes = if base10 {
                mako_mongodb_decimal::log10(decimal.bytes())
            } else {
                mako_mongodb_decimal::ln(decimal.bytes())
            };
            return Ok(Bson::Decimal128(Decimal128::from_bytes(bytes)));
        }
    }
    let value = as_double(value).expect("validated logarithm operand");
    if !(value > 0.0 || value.is_nan()) {
        let (code, name) = match (base10, classic) {
            (false, true) => (28766, "Location28766"),
            (true, true) => (28761, "Location28761"),
            (false, false) => (7157706, "Location7157706"),
            (true, false) => (7157708, "Location7157708"),
        };
        let operator = if base10 { "$log10" } else { "$ln" };
        let mut message = format!("{operator}'s argument must be a positive number");
        if classic {
            message.push_str(&format!(
                ", but is {}",
                crate::bson_diagnostic::stream_double(value)
            ));
        }
        return Err(Error::new(code, name, message));
    }
    Ok(Bson::Double(if base10 {
        value.log10()
    } else {
        value.ln()
    }))
}

pub(super) fn binary(value: &Bson, base: &Bson) -> Result<Bson> {
    if matches!(value, Bson::Decimal128(_)) || matches!(base, Bson::Decimal128(_)) {
        let decimal = Decimal::from_bson(value);
        let radix = Decimal::from_bson(base);
        let encoded_base = Bson::Decimal128(radix.clone().encode());
        let equals = |number| {
            compare_numbers(&encoded_base, &Bson::Int32(number))
                .map(|order| order == Ordering::Equal)
        };
        if positive(&decimal) && positive(&radix) && !equals(1)? {
            let input = decimal.encode().bytes();
            let result = if equals(2)? {
                mako_mongodb_decimal::log2(input)
            } else if equals(10)? {
                mako_mongodb_decimal::log10(input)
            } else {
                mako_mongodb_decimal::log(input, radix.encode().bytes())
            };
            return Ok(Bson::Decimal128(Decimal128::from_bytes(result)));
        }
    }
    let value = as_double(value).expect("validated logarithm operand");
    let base = as_double(base).expect("validated logarithm base");
    if !(value > 0.0 || value.is_nan()) {
        return Err(Error::new(
            28758,
            "Location28758",
            format!(
                "$log's argument must be a positive number, but is {}",
                crate::bson_diagnostic::stream_double(value)
            ),
        ));
    }
    if !((base > 0.0 && base != 1.0) || base.is_nan()) {
        return Err(Error::new(
            28759,
            "Location28759",
            format!(
                "$log's base must be a positive number not equal to 1, but is {}",
                crate::bson_diagnostic::stream_double(base)
            ),
        ));
    }
    Ok(Bson::Double(value.ln() / base.ln()))
}
