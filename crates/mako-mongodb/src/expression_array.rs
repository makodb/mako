//! Array expressions access shared values without serializing intermediates.
use super::Scope;
use super::{comparison, Context, Expression};
use crate::error::{Error, Result};
use crate::expression_value::{Data, Value};
use bson::Bson;

#[derive(Clone)]
pub(crate) enum Function {
    At(Box<[Expression; 2]>),
    First(Box<Expression>),
    Last(Box<Expression>),
    Size(Box<Expression>),
    In(Box<[Expression; 2]>),
}

impl Function {
    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let values = match operand {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let mut operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?;
        if matches!(operator, "$arrayElemAt" | "$in") {
            let parts = operands
                .try_into()
                .map_err(|_| arity(operator, 2, values.len()))?;
            return Ok(if operator == "$arrayElemAt" {
                Self::At(Box::new(parts))
            } else {
                Self::In(Box::new(parts))
            });
        }
        if operands.len() != 1 {
            return Err(arity(operator, 1, values.len()));
        }
        let operand = Box::new(operands.pop().unwrap());
        Ok(match operator {
            "$first" => Self::First(operand),
            "$last" => Self::Last(operand),
            "$size" => Self::Size(operand),
            _ => unreachable!("array expression dispatch is explicit"),
        })
    }

    pub fn is_constant(&self) -> bool {
        match self {
            Self::At(parts) | Self::In(parts) => parts.iter().all(Expression::is_constant),
            Self::First(operand) | Self::Last(operand) | Self::Size(operand) => {
                operand.is_constant()
            }
        }
    }

    pub fn optimize(self) -> Result<Self> {
        Ok(match self {
            Self::At(parts) => Self::At(optimize_pair(*parts)?),
            Self::In(parts) => Self::In(optimize_pair(*parts)?),
            Self::First(operand) => Self::First(Box::new(operand.optimize()?)),
            Self::Last(operand) => Self::Last(Box::new(operand.optimize()?)),
            Self::Size(operand) => Self::Size(Box::new(operand.optimize()?)),
        })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        match self {
            Self::At(parts) => {
                // Both children run before the nullish check and type validation.
                let value = parts[0].eval(root, None)?;
                let index = parts[1].eval(root, None)?;
                if nullish(value.as_ref()) || nullish(index.as_ref()) {
                    return Ok(Some(Value::null()));
                }
                let values = array(value.as_ref())
                    .ok_or_else(|| invalid_array("$arrayElemAt", true, value.as_ref()))?;
                let index = index
                    .as_ref()
                    .and_then(Value::scalar)
                    .filter(|value| crate::compare::rank(value) == 10)
                    .ok_or_else(|| {
                        Error::new(
                            28690,
                            "Location28690",
                            format!(
                                "$arrayElemAt's second argument must be a numeric value, but is {}",
                                super::inspection::type_name(index.as_ref())
                            ),
                        )
                    })?;
                let index = crate::key::numeric_integer(index)?
                    .and_then(|value| i32::try_from(value).ok())
                    .ok_or_else(|| {
                        Error::new(
                            28691,
                            "Location28691",
                            format!("$arrayElemAt's second argument must be representable as a 32-bit integer: {}",
                                crate::bson_diagnostic::stream_double(crate::arithmetic::as_double(index).expect("validated numeric array index"))),
                        )
                    })?;
                Ok(element(values, index))
            }
            Self::First(operand) | Self::Last(operand) => {
                let value = operand.eval(root, None)?;
                if nullish(value.as_ref()) {
                    return Ok(Some(Value::null()));
                }
                let first = matches!(self, Self::First(_));
                let operator = if first { "$first" } else { "$last" };
                let values = array(value.as_ref())
                    .ok_or_else(|| invalid_array(operator, false, value.as_ref()))?;
                let selected = if first { values.first() } else { values.last() };
                Ok(selected.cloned())
            }
            Self::Size(operand) => {
                let value = operand.eval(root, None)?;
                let values = array(value.as_ref()).ok_or_else(|| {
                    Error::new(
                        17124,
                        "Location17124",
                        format!(
                            "The argument to $size must be an array, but was of type: {}",
                            super::inspection::type_name(value.as_ref())
                        ),
                    )
                })?;
                let size = i32::try_from(values.len())
                    .map(Bson::Int32)
                    .unwrap_or_else(|_| Bson::Int64(values.len() as i64));
                Ok(Some(Value::from_bson(size)?))
            }
            Self::In(parts) => {
                let value = parts[0].eval(root, None)?;
                let values = parts[1].eval(root, None)?;
                let values = array(values.as_ref()).ok_or_else(|| {
                    Error::new(
                        40081,
                        "Location40081",
                        "$in requires an array as its second argument",
                    )
                })?;
                Ok(Some(Value::from_bson(Bson::Boolean(
                    comparison::contains(value.as_ref(), values)?,
                ))?))
            }
        }
    }
}

fn optimize_pair(parts: [Expression; 2]) -> Result<Box<[Expression; 2]>> {
    let [left, right] = parts;
    Ok(Box::new([left.optimize()?, right.optimize()?]))
}

fn nullish(value: Option<&Value>) -> bool {
    value.is_none_or(Value::is_nullish)
}

fn array(value: Option<&Value>) -> Option<&[Value]> {
    match value.map(Value::data) {
        Some(Data::Array(values)) => Some(values),
        _ => None,
    }
}

fn element(values: &[Value], index: i32) -> Option<Value> {
    let index = if index < 0 {
        values.len().checked_sub(index.unsigned_abs() as usize)?
    } else {
        index as usize
    };
    values.get(index).cloned()
}

fn arity(operator: &str, expected: usize, actual: usize) -> Error {
    Error::new(
        16020,
        "Location16020",
        format!(
            "Expression {operator} takes exactly {expected} arguments. {actual} were passed in."
        ),
    )
}

fn invalid_array(operator: &str, first: bool, value: Option<&Value>) -> Error {
    let argument = if first { "first argument" } else { "argument" };
    Error::new(
        28689,
        "Location28689",
        format!(
            "{operator}'s {argument} must be an array, but is {}",
            super::inspection::type_name(value)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_ends_omit_empty_results_and_preserve_nullish_operands() {
        // selection.empty / selection.absent. No element means missing.
        // A null or absent operand and a selected null element return null.
        let root = Value::object(Vec::new());
        let scope = Scope::new(&root);
        let empty = || Expression::Constant(Value::array(Vec::new()));
        for (edge, expected) in [(Function::First as fn(_) -> _, 18), (Function::Last, 63)] {
            let evaluate = |operand| edge(Box::new(operand)).evaluate(&scope).unwrap();
            assert!(evaluate(empty()).is_none());
            for input in [
                Expression::Constant(Value::null()),
                Expression::field(vec!["absent".into()]),
                Expression::Constant(Value::array(vec![Value::null()])),
            ] {
                assert_eq!(evaluate(input).unwrap().scalar(), Some(&Bson::Null));
            }
            let pair = Value::array(vec![Value::int32(18), Value::int32(63)]);
            assert_eq!(
                evaluate(Expression::Constant(pair)).unwrap().scalar(),
                Some(&Bson::Int32(expected))
            );
        }
        for index in [0, -1] {
            let offset = Expression::Constant(Value::from_bson(Bson::Int32(index)).unwrap());
            let at = Function::At(Box::new([empty(), offset]));
            assert!(at.evaluate(&scope).unwrap().is_none());
        }
    }

    #[test]
    fn shared_array_access_size_and_membership_do_not_expand_intermediates() {
        let mut left = Value::from_bson(Bson::Int32(1)).unwrap();
        let mut right = Value::from_bson(Bson::Int64(1)).unwrap();
        for _ in 0..80 {
            left = Value::object(vec![("a".into(), left.clone()), ("b".into(), left)]);
            right = Value::object(vec![("a".into(), right.clone()), ("b".into(), right)]);
        }
        assert_eq!(left.bytes(), usize::MAX);
        let root = Value::object(Vec::new());
        let array = Value::array(vec![left.clone(), Value::null()]);
        let first = Function::First(Box::new(Expression::Constant(array.clone())))
            .evaluate(&Scope::new(&root))
            .unwrap()
            .unwrap();
        assert_eq!(first.identity(), left.identity());
        assert_eq!(
            Function::Size(Box::new(Expression::Constant(array.clone())))
                .evaluate(&Scope::new(&root))
                .unwrap()
                .unwrap()
                .scalar(),
            Some(&Bson::Int32(2))
        );
        assert_eq!(
            Function::In(Box::new([
                Expression::Constant(right),
                Expression::Constant(array)
            ]))
            .evaluate(&Scope::new(&root))
            .unwrap()
            .unwrap()
            .scalar(),
            Some(&Bson::Boolean(true))
        );
    }
}
