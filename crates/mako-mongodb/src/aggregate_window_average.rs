//! Parse the two forms of $expMovingAvg and maintain one average per partition.
use super::{bson_type_name, numeric};
use crate::{
    arithmetic::{as_double, cast_decimal, MovingAverage},
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    key::{compare_numbers, numeric_i64},
};
use bson::{Bson, Document};
use std::cmp::Ordering;

pub(super) struct Average {
    pub(super) input: Expression,
    pub(super) state: MovingAverage,
    pub(super) smoothing: Bson,
}

const SHAPE: &str = concat!(
    "$expMovingAvg sub object must have exactly two fields: ",
    "An 'input' field, and either an 'N' field or an 'alpha' field"
);

fn invalid(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}

fn period(value: &Bson) -> Result<i64> {
    let number = as_double(value).ok_or_else(|| {
        invalid(format!(
            "'N' field must be an integer, but found type {}",
            bson_type_name(value)
        ))
    })?;
    // The reference tests integrality in double precision, then obtains the
    // period separately as a saturating integer. Its decimal-to-double check
    // clamps even negative decimals to the smallest positive normal double.
    let checked = if number.is_nan() {
        0.0
    } else if matches!(value, Bson::Decimal128(_)) {
        number.clamp(f64::MIN_POSITIVE, f64::MAX)
    } else {
        number
    };
    if checked != checked.floor() {
        let mut message = b"'N' field must be an integer, but found  N: ".to_vec();
        crate::bson_diagnostic::value(&mut message, value)?;
        message.extend_from_slice(b". To use a non-integer, use the 'alpha' argument instead");
        return Err(Error::from_bytes(9, "FailedToParse", message));
    }
    let n = numeric_i64(value)?.expect("validated numeric period");
    if n <= 0 {
        return Err(invalid(format!("'N' must be greater than zero. Got {n}")));
    }
    Ok(n)
}

fn alpha(value: &Bson) -> Result<MovingAverage> {
    if !numeric(value) {
        return Err(invalid("'alpha' must be a number"));
    }
    let coefficient = cast_decimal(value);
    let decimal = Bson::Decimal128(coefficient);
    if compare_numbers(&decimal, &Bson::Int32(0))? != Ordering::Greater
        || compare_numbers(&decimal, &Bson::Int32(1))? != Ordering::Less
    {
        let mut message = b"'alpha' must be between 0 and 1 (exclusive), found alpha: ".to_vec();
        crate::bson_diagnostic::value(&mut message, value)?;
        return Err(Error::from_bytes(9, "FailedToParse", message));
    }
    Ok(MovingAverage::from_alpha(&coefficient))
}

impl Average {
    pub(super) fn parse(
        spec: &Document,
        operand: &Bson,
        sort: Option<&Document>,
        context: &Context,
    ) -> Result<Self> {
        let options = operand
            .as_document()
            .filter(|_| spec.len() == 1)
            .ok_or_else(|| {
                invalid("$expMovingAvg must have exactly one argument that is an object")
            })?;
        let input = options
            .get("input")
            .filter(|_| options.len() == 2)
            .ok_or_else(|| invalid(SHAPE))?;
        if sort.is_none() {
            return Err(invalid("$expMovingAvg requires an explicit 'sortBy'"));
        }
        let input = Expression::parse(input, context)?;
        let (state, smoothing) = if let Some(n) = options.get("N") {
            let n = period(n)?;
            (MovingAverage::from_period(n), Bson::Int64(n))
        } else if let Some(a) = options.get("alpha") {
            (alpha(a)?, Bson::Decimal128(cast_decimal(a)))
        } else {
            return Err(invalid(format!(
                "Got unrecognized field in $expMovingAvg{SHAPE}"
            )));
        };
        Ok(Self {
            input,
            state,
            smoothing,
        })
    }

    pub(super) fn push(&mut self, row: &Value) -> Result<Value> {
        let value = self.input.evaluate(row, None)?;
        Value::from_bson(self.state.observe(value.as_ref().and_then(Value::scalar)))
    }
}
