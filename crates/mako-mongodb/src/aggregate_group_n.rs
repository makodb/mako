//! Initializers and bounded input-order storage for the N accumulators.
use super::super::error;
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::{Data, Value},
    key,
};
use bson::Bson;
use std::{cmp::Ordering, collections::VecDeque};

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

pub(super) fn parse(
    operand: &Bson,
    context: &Context,
    selection: bool,
) -> Result<(Expression, Expression)> {
    let fields = operand.as_document().ok_or_else(|| {
        error(
            if selection { 5787900 } else { 5787801 },
            "N accumulator requires an object",
        )
    })?;
    let (mut initializer, mut input) = (None, None);
    for (name, value) in fields {
        match name.as_str() {
            "n" => initializer = Some(Expression::parse(value, context)?),
            "input" => input = Some(Expression::parse(value, context)?),
            _ => return Err(error(5787901, "unknown N accumulator argument")),
        }
    }
    Ok((
        initializer.ok_or_else(|| error(5787906, "N accumulator requires n"))?,
        input.ok_or_else(|| error(5787907, "N accumulator requires input"))?,
    ))
}

pub(super) fn initialize(
    expression: &Expression,
    key: &Value,
    classic: bool,
    named_key: bool,
) -> Result<usize> {
    let constant = expression.is_constant();
    let empty = Value::object(Vec::new());
    let root = if classic && !matches!(key.data(), Data::Object { .. }) {
        &empty
    } else {
        key
    };
    let mut bound;
    let expression = if !classic && !named_key {
        bound = expression.clone();
        bound.bind_empty_group_root();
        &bound
    } else {
        expression
    };
    let (value, conversion_failure) = if classic {
        (expression.evaluate(root, None)?, false)
    } else {
        expression.evaluate_group_initializer(root)?
    };
    if !classic && !constant && conversion_failure {
        return Err(error(
            7695201,
            "N accumulator initializer did not produce its state",
        ));
    }
    validate(value.as_ref(), classic, constant)
}

fn validate(value: Option<&Value>, classic: bool, constant: bool) -> Result<usize> {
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
    let scalar = scalar
        .filter(|value| crate::compare::rank(value) == 10)
        .ok_or_else(|| error(5787902, "n must be numeric"))?;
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
                return Err(error(5787903, "n is outside the integral range"));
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
        return Err(error(5787903, "n must be integral"));
    }
    if integer <= 0 {
        return Err(error(5787908, "n must be positive"));
    }
    Ok(integer as usize)
}

pub(in crate::aggregate::grouping) struct Values {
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
        let value = value.unwrap_or_else(Value::null);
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
