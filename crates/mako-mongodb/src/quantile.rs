//! Common percentile specification validation and numeric conversion.
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::{Data, Value},
};
use bson::Bson;

pub(crate) fn parse(
    operand: &Bson,
    context: &Context,
    median: bool,
    expression: bool,
) -> Result<(Expression, Vec<f64>)> {
    let operator = if median { "$median" } else { "$percentile" };
    let Some(fields) = operand.as_document() else {
        let mut failure = error(
            match (median, expression) {
                (true, true) => 7436201,
                (false, true) => 7436200,
                (true, false) => 7436100,
                (false, false) => 7429703,
            },
            &format!("specification must be an object; found {operator}: "),
        );
        crate::bson_diagnostic::value(&mut failure.message, operand)?;
        return Err(failure);
    };
    let (mut input, mut probabilities, mut method) = (None, None, false);
    for (name, value) in fields {
        match name.as_str() {
            Some("input") => input = Some(value),
            Some("p") if !median => probabilities = Some(value),
            Some("method") => match value {
                Bson::Null | Bson::Undefined => (),
                Bson::String(value) if value == "approximate" => method = true,
                Bson::String(_) | Bson::RawString(_) => {
                    return Err(Error::bad_value(
                        "Currently only 'approximate' can be used as percentile 'method'.",
                    ))
                }
                _ => {
                    return Err(crate::ddl_request::wrong_type(
                        &format!("{operator}.method"),
                        value,
                        "string",
                    ))
                }
            },
            _ => return Err(crate::ddl_request::unknown(operator, name)),
        }
    }
    let missing = |field: &str| crate::ddl_request::missing(&format!("{operator}.{field}"));
    let input = input.ok_or_else(|| missing("input"))?;
    if !method {
        return Err(missing("method"));
    }
    if !median && probabilities.is_none() {
        return Err(missing("p"));
    }
    let input = Expression::parse(input, context)?;
    if median {
        return Ok((input, vec![0.5]));
    }
    let raw = probabilities.unwrap();
    let value = match Expression::parse(raw, context)?.optimize()? {
        Expression::Constant(value) => value,
        Expression::Remove => Value::missing(),
        _ => {
            let mut failure = error(
                7750300,
                "The $percentile 'p' field must be an array of constant values, but found value: ",
            );
            crate::bson_diagnostic::value(&mut failure.message, raw)?;
            failure.message.push(b'.');
            return Err(failure);
        }
    };
    let Data::Array(values) = value.data() else {
        return Err(invalid_probability(7750301, &value)?);
    };
    if values.is_empty() {
        return Err(invalid_probability(7750301, &value)?);
    }
    let probabilities = values
        .iter()
        .map(|value| {
            let Some(number) = value.scalar().and_then(numeric) else {
                return Err(invalid_probability(7750302, value)?);
            };
            if !(0.0..=1.0).contains(&number) {
                return Err(invalid_probability(7750303, value)?);
            }
            Ok(number)
        })
        .collect::<Result<_>>()?;
    Ok((input, probabilities))
}

fn invalid_probability(code: i32, value: &Value) -> Result<Error> {
    let mut failure = error(
        code,
        "The $percentile 'p' field must be an array of numbers from [0.0, 1.0], but found: ",
    );
    if let Some(number) = value.scalar().and_then(numeric) {
        failure
            .message
            .extend_from_slice(crate::bson_diagnostic::stream_double(number).as_bytes());
    } else {
        crate::bson_diagnostic::shared(&mut failure.message, value, true)?;
    }
    Ok(failure)
}

pub(crate) use crate::arithmetic::as_double as numeric;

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
