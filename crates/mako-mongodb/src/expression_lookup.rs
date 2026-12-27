//! Array truth tests and indexed membership preserve expression evaluation order.
use super::Scope;
use super::{compare_values, control, sets, Context, Expression};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::{cmp::Ordering, collections::HashMap, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    All,
    Any,
    Index,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operands: Vec<Expression>,
    pub classic: bool,
    cached: Option<Arc<Index>>,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::All => "$allElementsTrue",
            Operator::Any => "$anyElementTrue",
            Operator::Index => "$indexOfArray",
        }
    }

    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let operator = match operator {
            "$allElementsTrue" => Operator::All,
            "$anyElementTrue" => Operator::Any,
            "$indexOfArray" => Operator::Index,
            _ => unreachable!("registered array lookup expression"),
        };
        let operands = match operand {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        }
        .iter()
        .map(|value| Expression::parse(value, context))
        .collect::<Result<Vec<_>>>()?;
        if operator == Operator::Index {
            if !(2..=4).contains(&operands.len()) {
                return Err(error(28667, "$indexOfArray requires two to four arguments"));
            }
        } else if operands.len() != 1 {
            return Err(error(16020, "array truth test requires one argument"));
        }
        Ok(Self {
            operator,
            operands,
            classic: true,
            cached: None,
        })
    }

    pub fn requires_classic(&self) -> bool {
        self.operator != Operator::Any
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
    }

    pub fn clear_cache(&mut self) {
        self.cached = None;
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Expression> {
        self.operands = self
            .operands
            .into_iter()
            .map(|operand| operand.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        // Generic constant evaluation takes precedence over the indexed form's
        // validation, including its different error for a constant non-array.
        if self.operator == Operator::Index && !self.is_constant() {
            match &self.operands[0] {
                Expression::Remove => return Ok(Expression::Constant(Value::null())),
                Expression::Constant(value) if value.is_nullish() => {
                    return Ok(Expression::Constant(Value::null()));
                }
                Expression::Constant(value) => {
                    array(value, 50809)?;
                    self.cached = Some(Arc::new(Index::new(value.clone())?));
                }
                _ => (),
            }
        }
        Ok(Expression::Lookup(self))
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let input = self.operands[0].eval(root, None)?;
        if self.operator != Operator::Index {
            let code = match self.operator {
                Operator::All => 17040,
                Operator::Any if self.classic => 17041,
                Operator::Any => 7158300,
                Operator::Index => unreachable!(),
            };
            let input = input
                .as_ref()
                .ok_or_else(|| error(code, "expected an array"))?;
            let values = array(input, code)?;
            let all = self.operator == Operator::All;
            for value in values {
                if control::truthy(Some(value))? != all {
                    return Value::from_bson(Bson::Boolean(!all));
                }
            }
            return Value::from_bson(Bson::Boolean(all));
        }
        let Some(input) = input.filter(|value| !value.is_nullish()) else {
            return Ok(Value::null());
        };
        let values = array(&input, 40090)?;
        let start = self
            .operands
            .get(2)
            .map(|operand| bound(operand.eval(root, None)?.as_ref()))
            .transpose()?
            .unwrap_or(0);
        let end = self
            .operands
            .get(3)
            .map(|operand| bound(operand.eval(root, None)?.as_ref()))
            .transpose()?
            .unwrap_or(values.len())
            .min(values.len());
        // Bounds are validated before the needle, even for an empty range.
        let needle = self.operands[1]
            .eval(root, None)?
            .unwrap_or(Value::from_bson(Bson::Undefined)?);
        let position = if let Some(index) = &self.cached {
            index.find(&needle, start, end)?
        } else {
            let mut found = None;
            for (position, value) in values.iter().enumerate().take(end).skip(start) {
                if compare_values(value, &needle)? == Ordering::Equal {
                    found = Some(position);
                    break;
                }
            }
            found
        };
        Ok(Value::int32(position.map_or(-1, |index| index as i32)))
    }
}

struct Index {
    input: Value,
    buckets: HashMap<u64, Vec<usize>>,
}

impl Index {
    fn new(input: Value) -> Result<Self> {
        let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
        let mut memo = HashMap::new();
        for (index, value) in array(&input, 50809)?.iter().enumerate() {
            buckets
                .entry(sets::digest(value, &mut memo)?)
                .or_default()
                .push(index);
        }
        Ok(Self { input, buckets })
    }

    fn find(&self, needle: &Value, start: usize, end: usize) -> Result<Option<usize>> {
        let hash = sets::digest(needle, &mut HashMap::new())?;
        if let Some(indices) = self.buckets.get(&hash) {
            let values = array(&self.input, 50809)?;
            for index in &indices[indices.partition_point(|index| *index < start)..] {
                if *index >= end {
                    break;
                }
                // Hash collisions retain distinct values and all positions.
                if compare_values(&values[*index], needle)? == Ordering::Equal {
                    return Ok(Some(*index));
                }
            }
        }
        Ok(None)
    }
}

fn array(value: &Value, code: i32) -> Result<&[Value]> {
    match value.data() {
        Data::Array(values) => Ok(values),
        _ => Err(error(code, "array lookup requires an array")),
    }
}

fn bound(value: Option<&Value>) -> Result<usize> {
    let integer = value
        .and_then(Value::scalar)
        .map(crate::key::numeric_integer)
        .transpose()?
        .flatten()
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| {
            error(
                40096,
                "$indexOfArray bound must be an integral 32-bit number",
            )
        })?;
    usize::try_from(integer).map_err(|_| error(40097, "$indexOfArray bound must be nonnegative"))
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16020 => "Location16020",
        17040 => "Location17040",
        17041 => "Location17041",
        28667 => "Location28667",
        40090 => "Location40090",
        40096 => "Location40096",
        40097 => "Location40097",
        50809 => "Location50809",
        7158300 => "Location7158300",
        _ => unreachable!("registered array lookup error"),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_lookup_keeps_equivalent_positions_and_checks_hash_collisions() {
        let mut left = Value::int32(1);
        let mut right = Value::from_bson(Bson::Int64(1)).unwrap();
        for _ in 0..80 {
            left = Value::array(vec![left.clone(), left]);
            right = Value::array(vec![right.clone(), right]);
        }
        let different = Value::int32(3);
        let mut index = Index::new(Value::array(vec![
            different,
            left.clone(),
            right.clone(),
            left,
        ]))
        .unwrap();
        let hash = sets::digest(&right, &mut HashMap::new()).unwrap();
        index.buckets.get_mut(&hash).unwrap().insert(0, 0);
        assert_eq!(index.find(&right, 0, 4).unwrap(), Some(1));
        assert_eq!(index.find(&right, 2, 3).unwrap(), Some(2));
        assert_eq!(index.find(&right, 3, 4).unwrap(), Some(3));
        assert_eq!(index.find(&right, 4, 4).unwrap(), None);
        assert_eq!(index.find(&right, 2, 1).unwrap(), None);
    }
}
