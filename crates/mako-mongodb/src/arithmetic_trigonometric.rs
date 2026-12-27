//! Trigonometric domains preserve NaN inputs before numeric evaluation.
use super::{as_double, is_nan, Decimal};
use crate::{
    error::{Error, Result},
    key::compare_numbers,
};
use bson::{Bson, Decimal128};
use std::cmp::Ordering;

pub(crate) use mako_mongodb_decimal::Trigonometric;
use Trigonometric::*;

pub(crate) fn parse_trigonometric(name: &str) -> Option<Trigonometric> {
    Some(match name {
        "$acos" => Acos,
        "$acosh" => Acosh,
        "$asin" => Asin,
        "$asinh" => Asinh,
        "$atan" => Atan,
        "$atanh" => Atanh,
        "$cos" => Cos,
        "$cosh" => Cosh,
        "$sin" => Sin,
        "$sinh" => Sinh,
        "$tan" => Tan,
        "$tanh" => Tanh,
        "$degreesToRadians" => DegreesToRadians,
        "$radiansToDegrees" => RadiansToDegrees,
        _ => return None,
    })
}

pub(crate) fn trigonometric_name(operation: Trigonometric) -> &'static str {
    match operation {
        Acos => "$acos",
        Acosh => "$acosh",
        Asin => "$asin",
        Asinh => "$asinh",
        Atan => "$atan",
        Atanh => "$atanh",
        Cos => "$cos",
        Cosh => "$cosh",
        Sin => "$sin",
        Sinh => "$sinh",
        Tan => "$tan",
        Tanh => "$tanh",
        DegreesToRadians => "$degreesToRadians",
        RadiansToDegrees => "$radiansToDegrees",
    }
}

pub(crate) fn trigonometric_bounded(operation: Trigonometric) -> bool {
    matches!(operation, Acos | Acosh | Asin | Atanh | Cos | Sin | Tan)
}

pub(super) fn unary(operation: Trigonometric, value: &Bson, classic: bool) -> Result<Bson> {
    if trigonometric_bounded(operation) {
        if is_nan(value) {
            return Ok(value.clone());
        }
        let (valid, compact, spaced) = match operation {
            Acos | Asin | Atanh => (
                compare_numbers(value, &Bson::Int32(-1))? != Ordering::Less
                    && compare_numbers(value, &Bson::Int32(1))? != Ordering::Greater,
                "[-1,1]",
                "[-1, 1]",
            ),
            Acosh => (
                compare_numbers(value, &Bson::Int32(1))? != Ordering::Less,
                "[1,inf]",
                "[1, inf]",
            ),
            Cos | Sin | Tan => (
                match value {
                    Bson::Double(value) => value.is_finite(),
                    Bson::Decimal128(value) => {
                        matches!(Decimal::decode(value), Decimal::Finite { .. })
                    }
                    _ => true,
                },
                "(-inf,inf)",
                "(-inf, inf)",
            ),
            _ => unreachable!("only bounded operations validate a domain"),
        };
        if !valid {
            let name = trigonometric_name(operation);
            return Err(if classic {
                let value = match value {
                    Bson::Decimal128(value) => value.to_string(),
                    value => crate::bson_diagnostic::stream_double(
                        as_double(value).expect("numeric trigonometric input"),
                    ),
                };
                Error::new(
                    50989,
                    "Location50989",
                    format!("cannot apply {name} to {value}, value must be in {compact}"),
                )
            } else {
                Error::new(
                    7157803,
                    "Location7157803",
                    format!("Cannot apply {name}, value must be in {spaced}"),
                )
            });
        }
    }
    if let Bson::Decimal128(value) = value {
        return Ok(Bson::Decimal128(Decimal128::from_bytes(
            mako_mongodb_decimal::trigonometric(operation, value.bytes()),
        )));
    }
    let value = as_double(value).expect("validated trigonometric operand");
    Ok(Bson::Double(match operation {
        Acos => value.acos(),
        Acosh => value.acosh(),
        Asin => value.asin(),
        Asinh => value.asinh(),
        Atan => value.atan(),
        Atanh => value.atanh(),
        Cos => value.cos(),
        Cosh => value.cosh(),
        Sin => value.sin(),
        Sinh => value.sinh(),
        Tan => value.tan(),
        Tanh => value.tanh(),
        DegreesToRadians => value.to_radians(),
        RadiansToDegrees => value.to_degrees(),
    }))
}

pub(super) fn atan2(y: &Bson, x: &Bson) -> Bson {
    if matches!(y, Bson::Decimal128(_)) || matches!(x, Bson::Decimal128(_)) {
        let bytes = |value: &Bson| match value {
            Bson::Decimal128(value) => value.bytes(),
            value => Decimal::from_bson(value).encode().bytes(),
        };
        return Bson::Decimal128(Decimal128::from_bytes(mako_mongodb_decimal::atan2(
            bytes(y),
            bytes(x),
        )));
    }
    Bson::Double(
        as_double(y)
            .expect("validated atan2 y")
            .atan2(as_double(x).expect("validated atan2 x")),
    )
}
