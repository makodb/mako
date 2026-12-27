//! Round and truncation preserve precision validation and evaluation boundaries.
use super::Scope;
use super::{Context, Expression};
use crate::{
    arithmetic,
    error::{Error, Result},
    expression_value::Value,
    key,
};
use bson::Bson;

// The documented interval for both $round and $trunc is -20 < place < 100.
const PRECISIONS: std::ops::RangeInclusive<i64> = -19..=99;

#[derive(Clone)]
pub(crate) struct Function {
    truncate: bool,
    pub operands: Vec<Expression>,
    pub classic: bool,
    pub group_key: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        if self.truncate {
            "$trunc"
        } else {
            "$round"
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?;
        if !(1..=2).contains(&operands.len()) {
            return Err(error(28667, "rounding requires one or two arguments"));
        }
        Ok(Self {
            truncate: operator == "$trunc",
            operands,
            classic: true,
            group_key: false,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operands = self
            .operands
            .into_iter()
            .map(|value| value.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic && self.known_missing_initializer() {
            return Ok(Value::null());
        }
        if !self.classic && self.group_key {
            if matches!(&self.operands[0], Expression::Regex(function) if function.known_default_result())
            {
                return Err(error(5155300, "rounding requires a numeric argument"));
            }
            if let Expression::Constant(value) = &self.operands[0] {
                if value
                    .scalar()
                    .is_none_or(|value| crate::compare::rank(value) != 10)
                {
                    return Err(error(5155300, "rounding requires a numeric argument"));
                }
            }
        }
        let number = self.operands[0].eval(root, None)?;
        let mut precision = if self.classic {
            None
        } else {
            self.operands
                .get(1)
                .map(|value| value.eval(root, None))
                .transpose()?
        };
        let Some(number) = number.filter(|value| !value.is_nullish()) else {
            return Ok(Value::null());
        };
        let number = number
            .scalar()
            .filter(|value| {
                matches!(
                    value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                )
            })
            .ok_or_else(|| {
                error(
                    if self.classic { 51081 } else { 5155300 },
                    "rounding requires a numeric argument",
                )
            })?;
        if self.classic {
            precision = self
                .operands
                .get(1)
                .map(|value| value.eval(root, None))
                .transpose()?;
        }
        let place = if let Some(precision) = precision {
            let Some(precision) = precision.filter(|value| !value.is_nullish()) else {
                return Ok(Value::null());
            };
            self.precision(&precision)?
        } else {
            0
        };
        Value::from_bson(arithmetic::round_number(
            number,
            place,
            self.truncate,
            self.classic,
        )?)
    }

    fn precision(&self, value: &Value) -> Result<i32> {
        let scalar = value.scalar();
        if !self.classic {
            return scalar
                .map(key::numeric_integer)
                .transpose()?
                .flatten()
                .filter(|n| PRECISIONS.contains(n))
                .map(|n| n as i32)
                .ok_or_else(|| error(5155301, "precision must be an integer from -19 through 99"));
        }
        let coerced = match scalar {
            Some(value @ Bson::Double(_)) => key::numeric_truncated_integer(value)?
                .ok_or_else(|| error(31109, "precision cannot be converted to a 64-bit integer"))?,
            Some(value @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Decimal128(_))) => {
                key::numeric_i64(value)?.unwrap()
            }
            _ => {
                return Err(error(
                    16004,
                    "precision cannot be converted to a 64-bit integer",
                ))
            }
        };
        if scalar
            .map(key::numeric_integer)
            .transpose()?
            .flatten()
            .and_then(|value| i32::try_from(value).ok())
            .is_none()
        {
            return Err(error(51082, "precision must be integral"));
        }
        if !PRECISIONS.contains(&coerced) {
            return Err(error(51083, "precision must be from -19 through 99"));
        }
        Ok(coerced as i32)
    }

    pub fn known_missing_initializer(&self) -> bool {
        matches!(&self.operands[0], Expression::Constant(value) if value.is_nullish())
            || matches!(&self.operands[0], Expression::Replace(function) if function.known_null_result())
            || matches!(&self.operands[0], Expression::Regex(function) if function.known_null_result())
            || matches!(&self.operands[0], Expression::UnaryMath(function) if function.known_null_result())
    }
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16004 => "Location16004",
        28667 => "Location28667",
        31109 => "Location31109",
        51081 => "Location51081",
        51082 => "Location51082",
        51083 => "Location51083",
        5155300 => "Location5155300",
        5155301 => "Location5155301",
        _ => unreachable!(),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precision_is_exclusive_in_both_execution_paths() {
        for operator in ["$round", "$trunc"] {
            let mut function =
                Function::parse(operator, &Bson::Int32(7), &Context::default()).unwrap();
            for classic in [true, false] {
                function.classic = classic;
                for place in [-21, -20, -19, 0, 99, 100, 101] {
                    for input in [
                        Bson::Int32(place),
                        Bson::Int64(i64::from(place)),
                        Bson::Double(f64::from(place)),
                    ] {
                        let actual = function.precision(&Value::from_bson(input).unwrap());
                        if -20 < place && place < 100 {
                            assert_eq!(actual.unwrap(), place);
                        } else {
                            assert!(actual.is_err());
                        }
                    }
                }
            }
        }
    }
}
