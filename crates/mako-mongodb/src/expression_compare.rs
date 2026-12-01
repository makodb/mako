//! Expression comparison uses BSON value ordering, including missing values.
//! Shared intermediates are compared directly without serializing them.
use super::{Context, Expression};
use crate::error::{Error, Result};
use crate::expression_value::{Data, Value};
use bson::Bson;
use std::{cmp::Ordering, collections::HashSet};

#[derive(Clone)]
pub(crate) enum Operator {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
    Cmp,
}

pub(super) fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Expression> {
    let values = match operand {
        Bson::Array(values) => values.as_slice(),
        value => std::slice::from_ref(value),
    };
    // Parse children before checking arity, including malformed unused operands.
    let parts: [Expression; 2] = values
        .iter()
        .map(|value| Expression::parse(value, context))
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| Error::new(16020, "Location16020", "comparison requires two arguments"))?;
    let operator = match operator {
        "$eq" => Operator::Eq,
        "$ne" => Operator::Ne,
        "$gt" => Operator::Gt,
        "$gte" => Operator::Gte,
        "$lt" => Operator::Lt,
        "$lte" => Operator::Lte,
        "$cmp" => Operator::Cmp,
        _ => unreachable!("comparison operators are dispatched explicitly"),
    };
    Ok(Expression::Compare(operator, Box::new(parts)))
}

impl Operator {
    pub fn evaluate(&self, left: Option<&Value>, right: Option<&Value>) -> Result<Value> {
        let order = compare(left, right, &mut HashSet::new())?;
        Value::from_bson(match self {
            Self::Eq => Bson::Boolean(order == Ordering::Equal),
            Self::Ne => Bson::Boolean(order != Ordering::Equal),
            Self::Gt => Bson::Boolean(order == Ordering::Greater),
            Self::Gte => Bson::Boolean(order != Ordering::Less),
            Self::Lt => Bson::Boolean(order == Ordering::Less),
            Self::Lte => Bson::Boolean(order != Ordering::Greater),
            Self::Cmp => Bson::Int32(match order {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            }),
        })
    }
}

pub(super) fn contains(value: Option<&Value>, values: &[Value]) -> Result<bool> {
    let mut equal = HashSet::new();
    for other in values {
        if compare(value, Some(other), &mut equal)? == Ordering::Equal {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn compare_values(left: &Value, right: &Value) -> Result<Ordering> {
    compare(Some(left), Some(right), &mut HashSet::new())
}

fn rank(value: Option<&Value>) -> i32 {
    match value.map(Value::data) {
        None => 0,
        Some(Data::Scalar(value)) => crate::compare::rank(value),
        Some(Data::Object { .. }) => 20,
        Some(Data::Array(_)) => 25,
    }
}

fn compare(
    left: Option<&Value>,
    right: Option<&Value>,
    equal: &mut HashSet<(usize, usize)>,
) -> Result<Ordering> {
    let types = rank(left).cmp(&rank(right));
    if types != Ordering::Equal {
        return Ok(types);
    }
    let (Some(left), Some(right)) = (left, right) else {
        // Missing and undefined occupy the same comparison class.
        return Ok(Ordering::Equal);
    };
    if left.identity() == right.identity() {
        return Ok(Ordering::Equal);
    }
    if let (Data::Scalar(left), Data::Scalar(right)) = (left.data(), right.data()) {
        return crate::compare::compare(left, right);
    }
    let pair = (left.identity(), right.identity());
    if equal.contains(&pair) {
        return Ok(Ordering::Equal);
    }
    let order = match (left.data(), right.data()) {
        (Data::Array(left), Data::Array(right)) => {
            for (left, right) in left.iter().zip(right) {
                let order = compare(Some(left), Some(right), equal)?;
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            left.len().cmp(&right.len())
        }
        (Data::Object { fields: left, .. }, Data::Object { fields: right, .. }) => {
            for ((left_name, left), (right_name, right)) in left.iter().zip(right) {
                let order = rank(Some(left))
                    .cmp(&rank(Some(right)))
                    .then_with(|| left_name.cmp(right_name));
                if order != Ordering::Equal {
                    return Ok(order);
                }
                let order = compare(Some(left), Some(right), equal)?;
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            left.len().cmp(&right.len())
        }
        _ => unreachable!("equal comparison ranks have matching value shapes"),
    };
    if order == Ordering::Equal {
        // Cache equal containers to bound work for repeated shared subtrees.
        equal.insert(pair);
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_comparisons_do_not_materialize_or_expand_repeated_subtrees() {
        let mut left = Value::from_bson(Bson::Int32(1)).unwrap();
        let mut right = Value::from_bson(Bson::Int64(1)).unwrap();
        for _ in 0..80 {
            left = Value::object(vec![("a".into(), left.clone()), ("b".into(), left)]);
            right = Value::object(vec![("a".into(), right.clone()), ("b".into(), right)]);
        }
        assert_eq!(left.bytes(), usize::MAX);
        assert_eq!(
            Operator::Cmp
                .evaluate(Some(&left), Some(&right))
                .unwrap()
                .scalar(),
            Some(&Bson::Int32(0))
        );
        let greater = Value::object(vec![("a".into(), right.clone()), ("c".into(), right)]);
        let lesser = Value::object(vec![("a".into(), left.clone()), ("b".into(), left)]);
        assert_eq!(
            Operator::Cmp
                .evaluate(Some(&lesser), Some(&greater))
                .unwrap()
                .scalar(),
            Some(&Bson::Int32(-1))
        );
    }
}
