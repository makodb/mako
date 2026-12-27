//! Shared N specifications, numeric bounds and retained array values.
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    key,
};
use bson::Bson;
use std::{cmp::Ordering, collections::VecDeque};

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

pub(crate) fn parse(
    operand: &Bson,
    context: &Context,
    operator: &str,
) -> Result<(Expression, Expression)> {
    let Some(fields) = operand.as_document() else {
        let code = if matches!(operator, "$minN" | "$maxN") {
            5787900
        } else {
            5787801
        };
        let mut failure = error(
            code,
            &format!("specification must be an object; found {operator}: "),
        );
        crate::bson_diagnostic::value(&mut failure.message, operand)?;
        return Err(failure);
    };
    let (mut initializer, mut input) = (None, None);
    for (name, value) in fields {
        match name.as_str() {
            Some("n") => initializer = Some(Expression::parse(value, context)?),
            Some("input") => input = Some(Expression::parse(value, context)?),
            _ => {
                return Err(error(
                    5787901,
                    &format!("Unknown argument for 'n' operator: {name}"),
                ))
            }
        }
    }
    Ok((
        initializer.ok_or_else(|| error(5787906, "Missing value for 'n'"))?,
        input.ok_or_else(|| error(5787907, "Missing value for 'input'"))?,
    ))
}

pub(crate) fn validate(value: Option<&Value>, classic: bool, constant: bool) -> Result<usize> {
    let scalar = value.and_then(Value::scalar);
    if !classic {
        return scalar
            .map(key::numeric_integer)
            .transpose()?
            .flatten()
            .filter(|n| *n > 0)
            .map(|n| n as usize)
            .ok_or_else(|| {
                error(
                    if constant { 7548606 } else { 7548607 },
                    "n must be a positive 64-bit integer",
                )
            });
    }
    let invalid = |code| -> Result<usize> {
        let mut failure = error(code, "Value for 'n' must be of integral type, but found ");
        if let Some(value) = value {
            crate::bson_diagnostic::shared(&mut failure.message, value, false)?;
        } else {
            failure.message.extend_from_slice(b"MISSING");
        }
        Err(failure)
    };
    let Some(scalar) = scalar.filter(|value| crate::compare::rank(value) == 10) else {
        return invalid(5787902);
    };
    // Classic decimal coercion rounds to the nearest integer, then compares
    // that integer and the original value after converting both to double.
    // Fractions below double precision can therefore pass this validation.
    let (integer, double) = match scalar {
        Bson::Decimal128(decimal) => {
            let lower = Bson::Decimal128("-9223372036854775808.5".parse().unwrap());
            let upper = Bson::Decimal128("9223372036854775807.5".parse().unwrap());
            if key::compare_numbers(scalar, &lower)? == Ordering::Less
                || key::compare_numbers(scalar, &upper)? != Ordering::Less
            {
                return invalid(5787903);
            }
            (
                key::numeric_i64(scalar)?.unwrap(),
                decimal.to_string().parse::<f64>().unwrap(),
            )
        }
        Bson::Double(value) => (
            key::numeric_truncated_integer(scalar)?
                .ok_or_else(|| error(31109, "n cannot be converted to a 64-bit integer"))?,
            *value,
        ),
        Bson::Int32(value) => (i64::from(*value), f64::from(*value)),
        Bson::Int64(value) => (*value, *value as f64),
        _ => unreachable!(),
    };
    if integer as f64 != double {
        return invalid(5787903);
    }
    if integer <= 0 {
        return Err(error(
            5787908,
            &format!("'n' must be greater than 0, found {integer}"),
        ));
    }
    Ok(integer as usize)
}

pub(crate) struct Values {
    values: VecDeque<Value>,
    capacity: usize,
    bytes: usize,
    last: bool,
}

impl Values {
    pub fn new(capacity: usize, last: bool) -> Self {
        // A valid n may be i64::MAX. Allocate only as input arrives.
        Self {
            values: VecDeque::new(),
            capacity,
            bytes: 0,
            last,
        }
    }

    pub fn memory(&self) -> usize {
        self.bytes
    }

    pub fn is_full(&self) -> bool {
        self.values.len() == self.capacity
    }

    pub fn add(&mut self, value: Option<Value>) -> Result<()> {
        if self.values.len() == self.capacity {
            if !self.last {
                return Ok(());
            }
            let removed = self.values.pop_front().unwrap();
            self.bytes = self.bytes.saturating_sub(removed.memory());
        }
        let value = value
            .filter(|value| !value.is_missing())
            .unwrap_or_else(Value::null);
        self.bytes = self.bytes.saturating_add(value.memory());
        if self.bytes > MEMORY_LIMIT {
            return Err(Error::new(
                146,
                "ExceededMemoryLimit",
                "N accumulator exceeded its memory limit",
            ));
        }
        self.values.push_back(value);
        Ok(())
    }

    pub fn partial(&self) -> Value {
        Value::array(self.values.iter().cloned().collect())
    }

    pub fn value(self) -> Value {
        Value::array(self.values.into())
    }
}

pub(crate) fn error(code: i32, message: &str) -> Error {
    let name = match code {
        15 => "Overflow",
        31109 => "Location31109",
        5787801 => "Location5787801",
        5787900 => "Location5787900",
        5787901 => "Location5787901",
        5787902 => "Location5787902",
        5787903 => "Location5787903",
        5787906 => "Location5787906",
        5787907 => "Location5787907",
        5787908 => "Location5787908",
        5788200 => "Location5788200",
        7548606 => "Location7548606",
        7548607 => "Location7548607",
        _ => unreachable!("registered N validation error"),
    };
    Error::new(code, name, message)
}
