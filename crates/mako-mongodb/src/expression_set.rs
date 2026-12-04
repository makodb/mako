//! Set operations retain BSON representatives while comparing by BSON equality.
use super::Scope;
use super::{compare_values, Context, Expression};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::{
    cmp::Ordering,
    collections::{hash_map::DefaultHasher, HashMap},
    hash::{Hash, Hasher},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Difference,
    Equals,
    Intersection,
    Subset,
    Union,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operands: Vec<Expression>,
    pub classic: bool,
    parsed_classic: bool,
    cached: Option<(usize, Arc<Values>)>,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::Difference => "$setDifference",
            Operator::Equals => "$setEquals",
            Operator::Intersection => "$setIntersection",
            Operator::Subset => "$setIsSubset",
            Operator::Union => "$setUnion",
        }
    }

    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let operator = match operator {
            "$setDifference" => Operator::Difference,
            "$setEquals" => Operator::Equals,
            "$setIntersection" => Operator::Intersection,
            "$setIsSubset" => Operator::Subset,
            "$setUnion" => Operator::Union,
            _ => unreachable!("registered set expression"),
        };
        let operands = match operand {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        }
        .iter()
        .map(|value| Expression::parse(value, context))
        .collect::<Result<Vec<_>>>()?;
        match operator {
            Operator::Difference | Operator::Subset if operands.len() != 2 => {
                return Err(error(16020, "set expression requires two arguments"));
            }
            Operator::Equals if operands.len() < 2 => {
                return Err(error(17045, "$setEquals requires at least two arguments"));
            }
            _ => (),
        }
        let parsed_classic = operands.len() > 100;
        Ok(Self {
            operator,
            operands,
            classic: true,
            parsed_classic,
            cached: None,
        })
    }

    pub fn requires_classic(&self) -> bool {
        self.parsed_classic
    }

    pub fn clear_cache(&mut self) {
        self.cached = None;
    }

    pub fn is_constant(&self) -> bool {
        // Equality's optimizer caches a constant operand but keeps the
        // expression dynamic, including when every operand is constant.
        self.operator != Operator::Equals && self.operands.iter().all(Expression::is_constant)
    }

    pub fn known_missing_initializer(&self) -> bool {
        self.operands.first().is_some_and(|operand| match operand {
            Expression::Constant(value) => value.is_nullish(),
            Expression::Math(function) => function.known_missing_initializer(),
            Expression::BinaryMath(function) => function.known_missing_initializer(),
            Expression::Rounding(function) => function.known_missing_initializer(),
            Expression::Sequence(function) => function.known_missing_initializer(),
            Expression::Set(function) => function.known_missing_initializer(),
            _ => false,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        let operands = std::mem::take(&mut self.operands);
        for (index, operand) in operands.into_iter().enumerate() {
            let operand = operand.optimize_tracking(classic)?;
            if self.operator == Operator::Equals {
                if let Some(value) = constant(&operand) {
                    let values = array(value, 5887502)?;
                    if self.cached.is_none() {
                        self.cached = Some((index, Arc::new(Values::from_slice(values)?)));
                    }
                }
            }
            self.operands.push(operand);
        }
        if self.is_constant() {
            return Ok(self);
        }
        if self.operator == Operator::Subset {
            if let Some(value) = constant(&self.operands[1]) {
                let values = array(value, 17311)?;
                self.cached = Some((1, Arc::new(Values::from_slice(values)?)));
            }
        }
        if matches!(self.operator, Operator::Intersection | Operator::Union) {
            let mut pending = std::mem::take(&mut self.operands);
            pending.reverse();
            let mut constants = Vec::new();
            while let Some(operand) = pending.pop() {
                match operand {
                    Expression::Constant(_) | Expression::Remove => constants.push(operand),
                    Expression::Set(function) if function.operator == self.operator => {
                        pending.extend(function.operands.into_iter().rev());
                    }
                    operand => self.operands.push(operand),
                }
            }
            if constants.len() > 1 {
                let value = Self {
                    operator: self.operator,
                    operands: constants,
                    classic: true,
                    parsed_classic: false,
                    cached: None,
                }
                .evaluate(&Scope::new(&Value::object(Vec::new())))?;
                self.operands.push(Expression::Constant(value));
            } else {
                self.operands.extend(constants);
            }
        }
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic {
            // A leading known-null branch removes all remaining bindings in
            // the newer optimizer. Later null operands retain those bindings.
            if self.known_missing_initializer() {
                return Ok(Value::null());
            }
            let values = self
                .operands
                .iter()
                .rev()
                .map(|operand| operand.eval(root, None))
                .collect::<Result<Vec<_>>>()?;
            if values
                .iter()
                .any(|value| value.as_ref().is_none_or(Value::is_nullish))
            {
                return Ok(Value::null());
            }
            let arrays = values
                .iter()
                .rev()
                .map(|value| array(value.as_ref(), 7158100))
                .collect::<Result<Vec<_>>>()?;
            return self.newer(&arrays);
        }
        match self.operator {
            Operator::Difference => {
                let left = self.operands[0].eval(root, None)?;
                let right = self.operands[1].eval(root, None)?;
                if left.as_ref().is_none_or(Value::is_nullish)
                    || right.as_ref().is_none_or(Value::is_nullish)
                {
                    return Ok(Value::null());
                }
                difference(
                    array(left.as_ref(), 17048)?,
                    array(right.as_ref(), 17049)?,
                    false,
                )
            }
            Operator::Subset => {
                let left = self.operands[0].eval(root, None)?;
                if let Some((_, right)) = &self.cached {
                    return boolean(right.includes(array(left.as_ref(), 17310)?)?);
                }
                let right = self.operands[1].eval(root, None)?;
                let left = array(left.as_ref(), 17046)?;
                let right = Values::from_slice(array(right.as_ref(), 17042)?)?;
                boolean(right.includes(left)?)
            }
            Operator::Equals => {
                let (index, first) = match &self.cached {
                    Some((index, values)) => (*index, values.clone()),
                    None => {
                        let value = self.operands[0].eval(root, None)?;
                        (
                            0,
                            Arc::new(Values::from_slice(array(value.as_ref(), 17044)?)?),
                        )
                    }
                };
                for (other, operand) in self.operands.iter().enumerate() {
                    if other != index {
                        let value = operand.eval(root, None)?;
                        let next = Values::from_slice(array(value.as_ref(), 17044)?)?;
                        if !first.equals(&next)? {
                            return boolean(false);
                        }
                    }
                }
                boolean(true)
            }
            Operator::Union | Operator::Intersection => {
                let mut result = Values::default();
                for (index, operand) in self.operands.iter().enumerate() {
                    let value = operand.eval(root, None)?;
                    if value.as_ref().is_none_or(Value::is_nullish) {
                        return Ok(Value::null());
                    }
                    let values = array(
                        value.as_ref(),
                        if self.operator == Operator::Union {
                            17043
                        } else {
                            17047
                        },
                    )?;
                    if self.operator == Operator::Union {
                        result.extend_union(values, true)?;
                    } else if index == 0 {
                        result = Values::from_slice(values)?;
                    } else if !result.values.is_empty() {
                        let mut next = Values::from_slice(values)?;
                        if next.values.len() < result.values.len() {
                            std::mem::swap(&mut result, &mut next);
                        }
                        result = result.intersection(&next)?;
                    }
                }
                crate::selection_order::compatibility_sort(&mut result.values, &compare_values)?;
                Ok(Value::array(result.values))
            }
        }
    }

    fn newer(&self, arrays: &[&[Value]]) -> Result<Value> {
        match self.operator {
            Operator::Difference => difference(arrays[0], arrays[1], true),
            Operator::Subset => boolean(Values::from_slice(arrays[1])?.includes(arrays[0])?),
            Operator::Equals => {
                let first = Values::from_slice(arrays[0])?;
                for values in &arrays[1..] {
                    if !first.equals(&Values::from_slice(values)?)? {
                        return boolean(false);
                    }
                }
                boolean(true)
            }
            Operator::Union => {
                let mut result = Values::default();
                for values in arrays {
                    result.extend_union(values, false)?;
                }
                native_result(result.values)
            }
            Operator::Intersection => {
                let mut result = arrays.first().map_or_else(
                    || Ok(Values::default()),
                    |values| Values::from_slice(values),
                )?;
                for values in arrays.iter().skip(1) {
                    if result.values.is_empty() {
                        break;
                    }
                    result = result.intersection(&Values::from_slice(values)?)?;
                }
                native_result(result.values)
            }
        }
    }
}

fn constant(expression: &Expression) -> Option<Option<&Value>> {
    match expression {
        Expression::Constant(value) => Some(Some(value)),
        Expression::Remove => Some(None),
        _ => None,
    }
}

fn array(value: Option<&Value>, code: i32) -> Result<&[Value]> {
    match value.map(Value::data) {
        Some(Data::Array(values)) => Ok(values),
        _ if code == 17046 => Err(error(
            code,
            &format!(
                "both operands of $setIsSubset must be arrays. First argument is of type: {}",
                super::inspection::type_name(value)
            ),
        )),
        _ => Err(error(code, "set expression requires array operands")),
    }
}

fn boolean(value: bool) -> Result<Value> {
    Value::from_bson(Bson::Boolean(value))
}

fn native_result(mut values: Vec<Value>) -> Result<Value> {
    // Set result order is unspecified. Canonical order keeps equal native sets
    // interchangeable as nested values and group keys without exposing hash
    // table iteration order.
    crate::selection_order::compatibility_sort(&mut values, &compare_values)?;
    Ok(Value::array_set(values))
}

fn difference(left: &[Value], right: &[Value], native: bool) -> Result<Value> {
    let mut excluded = Values::from_slice(right)?;
    let mut memo = HashMap::new();
    let mut result = Vec::new();
    for value in left {
        if excluded.insert(value, &mut memo)? {
            result.push(value.clone());
        }
    }
    if native {
        native_result(result)
    } else {
        Ok(Value::array(result))
    }
}

#[derive(Default)]
struct Values {
    values: Vec<Value>,
    buckets: HashMap<u64, Vec<usize>>,
    bytes: usize,
}

impl Values {
    fn from_slice(values: &[Value]) -> Result<Self> {
        let mut result = Self::default();
        let mut memo = HashMap::new();
        for value in values {
            result.insert(value, &mut memo)?;
        }
        Ok(result)
    }

    fn contains(&self, value: &Value, memo: &mut HashMap<usize, u64>) -> Result<bool> {
        if let Some(bucket) = self.buckets.get(&digest(value, memo)?) {
            for index in bucket {
                if compare_values(value, &self.values[*index])? == Ordering::Equal {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn insert(&mut self, value: &Value, memo: &mut HashMap<usize, u64>) -> Result<bool> {
        if self.contains(value, memo)? {
            return Ok(false);
        }
        self.buckets
            .entry(memo[&value.identity()])
            .or_default()
            .push(self.values.len());
        self.values.push(value.clone());
        Ok(true)
    }

    fn includes(&self, values: &[Value]) -> Result<bool> {
        let mut memo = HashMap::new();
        for value in values {
            if !self.contains(value, &mut memo)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn equals(&self, other: &Self) -> Result<bool> {
        Ok(self.values.len() == other.values.len() && self.includes(&other.values)?)
    }

    fn intersection(self, other: &Self) -> Result<Self> {
        let mut result = Self::default();
        let mut memo = HashMap::new();
        for value in &self.values {
            if other.contains(value, &mut memo)? {
                result.insert(value, &mut memo)?;
            }
        }
        Ok(result)
    }

    fn extend_union(&mut self, values: &[Value], classic: bool) -> Result<()> {
        // Memoized identities belong to this live operand. A later operand
        // can reuse an allocation address after a temporary value is dropped.
        let mut memo = HashMap::new();
        for value in values {
            if self.insert(value, &mut memo)? {
                self.bytes = self.bytes.saturating_add(value.expression_memory(classic));
                if self.bytes > i32::MAX as usize {
                    return Err(Error::new(
                        146,
                        "ExceededMemoryLimit",
                        "$setUnion exceeds its memory limit",
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(super) fn digest(root: &Value, memo: &mut HashMap<usize, u64>) -> Result<u64> {
    let mut pending = vec![(root, false)];
    while let Some((value, visited)) = pending.pop() {
        if memo.contains_key(&value.identity()) {
            continue;
        }
        if !visited && !matches!(value.data(), Data::Missing | Data::Scalar(_)) {
            pending.push((value, true));
            match value.data() {
                Data::Array(values) => pending.extend(values.iter().map(|value| (value, false))),
                Data::Object { fields, .. } => {
                    pending.extend(fields.iter().map(|(_, value)| (value, false)))
                }
                Data::Missing | Data::Scalar(_) => unreachable!(),
            }
            continue;
        }
        let mut hash = DefaultHasher::new();
        match value.data() {
            Data::Missing => {
                0u8.hash(&mut hash);
                crate::ordered_key::encode(&Bson::Undefined)?.hash(&mut hash);
            }
            Data::Scalar(scalar) => {
                0u8.hash(&mut hash);
                crate::ordered_key::encode(scalar)?.hash(&mut hash);
            }
            Data::Array(values) => {
                1u8.hash(&mut hash);
                values.len().hash(&mut hash);
                for value in values {
                    memo[&value.identity()].hash(&mut hash);
                }
            }
            Data::Object { fields, .. } => {
                2u8.hash(&mut hash);
                fields.len().hash(&mut hash);
                for (name, value) in fields {
                    name.hash(&mut hash);
                    memo[&value.identity()].hash(&mut hash);
                }
            }
        }
        memo.insert(value.identity(), hash.finish());
    }
    Ok(memo[&root.identity()])
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16020 => "Location16020",
        17042 => "Location17042",
        17043 => "Location17043",
        17044 => "Location17044",
        17045 => "Location17045",
        17046 => "Location17046",
        17047 => "Location17047",
        17048 => "Location17048",
        17049 => "Location17049",
        17310 => "Location17310",
        17311 => "Location17311",
        5887502 => "Location5887502",
        7158100 => "Location7158100",
        _ => unreachable!("registered set error"),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_set_allocation_and_storage_match_captured_reference() {
        for line in include_str!("../tests/fixtures/array_set_memory.tsv").lines() {
            if line.starts_with('#') {
                continue;
            }
            let columns: Vec<_> = line.split('\t').collect();
            let bytes = columns[0]
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            for classic in [true, false] {
                let root = Value::from_document(crate::codec::decode(&bytes).unwrap()).unwrap();
                let mut expression = Expression::parse(
                    &Bson::Document(bson::doc! {
                        "$setDifference": ["$v", []]
                    }),
                    &Context::default(),
                )
                .unwrap()
                .optimize()
                .unwrap();
                expression.configure_group_execution(classic);
                let value = expression.evaluate(&root, None).unwrap().unwrap();
                let expected = columns[if classic { 1 } else { 2 }]
                    .parse::<usize>()
                    .unwrap();
                let restored = crate::expression_value::storage::decode(
                    &crate::expression_value::storage::serialize(&value).unwrap(),
                )
                .unwrap();
                for output in [value.clone(), value.owned(), restored] {
                    assert_eq!(output.expression_memory(classic), expected, "{line}");
                }
            }
        }
    }

    #[test]
    fn set_hashing_keeps_deep_shared_values_bounded() {
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let mut value = Value::int32(1);
                for _ in 0..40_000 {
                    value = Value::array(vec![value.clone(), value]);
                }
                assert_eq!(value.bytes(), usize::MAX);
                let set = Values::from_slice(&[value.clone(), value.clone()]).unwrap();
                assert_eq!(set.values.len(), 1);
                assert!(set.includes(&[value]).unwrap());
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
