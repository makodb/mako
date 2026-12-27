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
    Ok(Expression::Compare(operator, Box::new(parts), true))
}

impl Operator {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Eq => "$eq",
            Self::Ne => "$ne",
            Self::Gt => "$gt",
            Self::Gte => "$gte",
            Self::Lt => "$lt",
            Self::Lte => "$lte",
            Self::Cmp => "$cmp",
        }
    }

    pub fn evaluate(
        &self,
        left: Option<&Value>,
        right: Option<&Value>,
        classic: bool,
    ) -> Result<Value> {
        let order = if classic {
            compare(left, right, &mut HashSet::new())?
        } else {
            native_order(left, right, &mut HashSet::new())?.unwrap_or_else(|| {
                let exists = |value: Option<&Value>| {
                    value.is_some_and(|value| !matches!(value.scalar(), Some(Bson::Undefined)))
                };
                exists(left).cmp(&exists(right))
            })
        };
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

pub(super) fn compare_native_values(left: &Value, right: &Value) -> Result<Option<Ordering>> {
    native_order(Some(left), Some(right), &mut HashSet::new())
}

// The newer comparator has no ordering between unequal native sets. Its
// expression lowering falls back to comparing operand existence in that case.
fn native_order(
    left: Option<&Value>,
    right: Option<&Value>,
    equal: &mut HashSet<(usize, usize)>,
) -> Result<Option<Ordering>> {
    let left = left.filter(|value| !value.is_missing());
    let right = right.filter(|value| !value.is_missing());
    let (Some(a), Some(b)) = (left, right) else {
        return compare(left, right, equal).map(Some);
    };
    if let (Data::Scalar(left), Data::Scalar(right)) = (a.data(), b.data()) {
        return crate::compare::compare(left, right).map(Some);
    }
    if rank(left) != rank(right)
        || a.identity() == b.identity()
        || matches!((a.data(), b.data()), (Data::Scalar(_), Data::Scalar(_)))
    {
        return compare(left, right, equal).map(Some);
    }
    let pair = (a.identity(), b.identity());
    if equal.contains(&pair) {
        return Ok(Some(Ordering::Equal));
    }
    if a.is_array_set() && b.is_array_set() {
        return Ok((compare_values(a, b)? == Ordering::Equal).then_some(Ordering::Equal));
    }
    let order = match (a.data(), b.data()) {
        (Data::Array(a), Data::Array(b)) => {
            for (a, b) in a.iter().zip(b) {
                let order = native_order(Some(a), Some(b), equal)?;
                if order != Some(Ordering::Equal) {
                    return Ok(order);
                }
            }
            a.len().cmp(&b.len())
        }
        (Data::Object { fields: a, .. }, Data::Object { fields: b, .. }) => {
            for ((an, a), (bn, b)) in a.iter().zip(b) {
                let order = rank(Some(a)).cmp(&rank(Some(b))).then_with(|| an.cmp(bn));
                if order != Ordering::Equal {
                    return Ok(Some(order));
                }
                let order = native_order(Some(a), Some(b), equal)?;
                if order != Some(Ordering::Equal) {
                    return Ok(order);
                }
            }
            a.len().cmp(&b.len())
        }
        _ => unreachable!("equal comparison ranks have matching shapes"),
    };
    if order == Ordering::Equal {
        equal.insert(pair);
    }
    Ok(Some(order))
}

fn rank(value: Option<&Value>) -> i32 {
    match value.map(Value::data) {
        None | Some(Data::Missing) => 0,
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
    let left = left.filter(|value| !value.is_missing());
    let right = right.filter(|value| !value.is_missing());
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
        return crate::compare::classic(left, right);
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
        (Data::Object { fields: a, .. }, Data::Object { fields: b, .. }) => {
            // Iterating classic documents materializes each visited BSON field.
            // Those caches remain observable in later allocation accounting.
            left.enable_cursor_cache();
            right.enable_cursor_cache();
            for ((left_name, a), (right_name, b)) in a.iter().zip(b) {
                left.cache_field(left_name);
                right.cache_field(right_name);
                let order = rank(Some(a))
                    .cmp(&rank(Some(b)))
                    .then_with(|| left_name.cmp(right_name));
                if order != Ordering::Equal {
                    return Ok(order);
                }
                let order = compare(Some(a), Some(b), equal)?;
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            a.len().cmp(&b.len())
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
                .evaluate(Some(&left), Some(&right), true)
                .unwrap()
                .scalar(),
            Some(&Bson::Int32(0))
        );
        let greater = Value::object(vec![("a".into(), right.clone()), ("c".into(), right)]);
        let lesser = Value::object(vec![("a".into(), left.clone()), ("b".into(), left)]);
        assert_eq!(
            Operator::Cmp
                .evaluate(Some(&lesser), Some(&greater), true)
                .unwrap()
                .scalar(),
            Some(&Bson::Int32(-1))
        );
    }
}
