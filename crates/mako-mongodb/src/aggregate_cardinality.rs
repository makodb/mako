//! Shared numeric argument validation for aggregation skip and limit stages.
use crate::error::{Error, Result};
use bson::Bson;

pub(super) fn parse(name: &str, operand: &Bson) -> Result<u64> {
    let integer = crate::key::numeric_integer(operand)?;
    let reason = match operand {
        Bson::Int32(_) | Bson::Int64(_) => None,
        Bson::Double(value) if value.is_nan() => Some("Expected an integer, but found NaN in: "),
        Bson::Double(value) if !value.is_finite() || integer.is_none() && value.fract() == 0.0 => {
            Some("Cannot represent as a 64-bit integer: ")
        }
        Bson::Double(_) if integer.is_none() => Some("Expected an integer: "),
        Bson::Double(_) => None,
        Bson::Decimal128(_) if integer.is_none() => Some("Cannot represent as a 64-bit integer: "),
        Bson::Decimal128(_) => None,
        _ => Some("Expected a number in: "),
    };
    let reason = reason.or_else(|| {
        integer
            .filter(|value| *value < 0)
            .map(|_| "Expected a non-negative number in: ")
    });
    if let Some(reason) = reason {
        let (code, code_name) = if name == "$skip" {
            (5107200, "Location5107200")
        } else {
            (5107201, "Location5107201")
        };
        let mut message =
            format!("invalid argument to {name} stage: {reason}{name}: ").into_bytes();
        crate::bson_diagnostic::value(&mut message, operand)?;
        return Err(Error::from_bytes(code, code_name, message));
    }
    let value = integer.expect("numeric integer validated") as u64;
    if name == "$limit" && value == 0 {
        return Err(Error::new(
            15958,
            "Location15958",
            "the limit must be positive",
        ));
    }
    Ok(value)
}
