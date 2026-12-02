//! Common percentile specification validation and numeric conversion.
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Data,
};
use bson::Bson;

pub(crate) fn parse(
    operand: &Bson,
    context: &Context,
    median: bool,
    expression: bool,
) -> Result<(Expression, Vec<f64>)> {
    let fields = operand.as_document().ok_or_else(|| {
        error(
            match (median, expression) {
                (true, true) => 7436201,
                (false, true) => 7436200,
                (true, false) => 7436100,
                (false, false) => 7429703,
            },
            "quantile specification must be an object",
        )
    })?;
    let (mut input, mut probabilities, mut method) = (None, None, false);
    for (name, value) in fields {
        match name.as_str() {
            "input" => input = Some(value),
            "p" if !median => probabilities = Some(value),
            "method" => match value {
                Bson::Null | Bson::Undefined => (),
                Bson::String(value) if value == "approximate" => method = true,
                Bson::String(_) => return Err(Error::bad_value("unknown percentile method")),
                _ => return Err(Error::new(14, "TypeMismatch", "method must be a string")),
            },
            _ => {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    "unknown quantile field",
                ))
            }
        }
    }
    let missing = || {
        Error::new(
            40414,
            "IDLFailedToParse",
            "required quantile field is missing",
        )
    };
    let input = input.ok_or_else(missing)?;
    if !method || (!median && probabilities.is_none()) {
        return Err(missing());
    }
    let input = Expression::parse(input, context)?;
    if median {
        return Ok((input, vec![0.5]));
    }
    let value = match Expression::parse(probabilities.unwrap(), context)?.optimize()? {
        Expression::Constant(value) => value,
        Expression::Remove => return Err(error(7750301, "percentile p must be a nonempty array")),
        _ => return Err(error(7750300, "percentile p must be constant")),
    };
    let Data::Array(values) = value.data() else {
        return Err(error(7750301, "percentile p must be a nonempty array"));
    };
    if values.is_empty() {
        return Err(error(7750301, "percentile p must be a nonempty array"));
    }
    let probabilities = values
        .iter()
        .map(|value| {
            let number = value
                .scalar()
                .and_then(numeric)
                .ok_or_else(|| error(7750302, "percentile p elements must be numeric"))?;
            if !number.is_finite() || !(0.0..=1.0).contains(&number) {
                return Err(error(7750303, "percentile p must be between zero and one"));
            }
            Ok(number)
        })
        .collect::<Result<_>>()?;
    Ok((input, probabilities))
}

pub(crate) fn numeric(value: &Bson) -> Option<f64> {
    Some(match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        Bson::Decimal128(value) => {
            let bits = u128::from_le_bytes(value.bytes());
            if bits >> 122 & 31 == 31 {
                // Decimal NaNs carry a 33-digit payload. Binary conversion
                // quiets signaling NaNs and retains the high 51 payload bits.
                let payload = bits & ((1u128 << 110) - 1);
                let payload = if payload < 10u128.pow(33) {
                    (payload >> 59) as u64
                } else {
                    0
                };
                f64::from_bits(((bits >> 127) as u64) << 63 | 0x7ff8_0000_0000_0000 | payload)
            } else {
                value.to_string().parse().expect("decimal number")
            }
        }
        _ => return None,
    })
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        7429703 => "Location7429703",
        7436100 => "Location7436100",
        7436200 => "Location7436200",
        7436201 => "Location7436201",
        7750300 => "Location7750300",
        7750301 => "Location7750301",
        7750302 => "Location7750302",
        7750303 => "Location7750303",
        _ => unreachable!("registered percentile validation error"),
    };
    Error::new(code, name, message)
}
