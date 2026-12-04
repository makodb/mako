//! Array-local scopes for mapping, filtering and left-to-right reduction.
use super::{
    control,
    scope::{Binding, Frame},
    Context, Expression, Scope,
};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::collections::{HashMap, HashSet};

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Map,
    Filter,
    Reduce,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    variable: usize,
    pub variable_name: bson::FieldName,
    accumulator: Option<usize>,
    pub input: Box<Expression>,
    pub body: Box<Expression>,
    pub initial: Option<Box<Expression>>,
    pub limit: Option<Box<Expression>>,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::Map => "$map",
            Operator::Filter => "$filter",
            Operator::Reduce => "$reduce",
        }
    }

    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        if operator == "$reduce" {
            return Self::parse_reduce(operand, context);
        }
        let map = operator == "$map";
        let fields = operand.as_document().ok_or_else(|| {
            error(
                if map { 16878 } else { 28646 },
                "array iteration requires an object",
            )
        })?;
        let (mut input, mut name, mut body, mut limit) = (None, None, None, None);
        for (key, value) in fields {
            match key.as_str() {
                Some("input") => input = Some(value),
                Some("as") => name = Some(value),
                Some("in") if map => body = Some(value),
                Some("cond") if !map => body = Some(value),
                Some("limit") if !map => {
                    if context.api_strict() {
                        return Err(error(323, "$filter limit is not in API Version 1"));
                    }
                    limit = Some(value);
                }
                _ => {
                    return Err(error(
                        if map { 16879 } else { 28647 },
                        "unknown array iteration argument",
                    ))
                }
            }
        }
        let input = input.ok_or_else(|| {
            error(
                if map { 16880 } else { 28648 },
                "array iteration requires input",
            )
        })?;
        let body = body.ok_or_else(|| {
            error(
                if map { 16882 } else { 28650 },
                "array iteration requires a body",
            )
        })?;
        let input = Box::new(Expression::parse(input, context)?);
        // Non-string 'as' becomes an invalid empty variable name in the reference.
        let name = name.map_or(b"this".as_slice(), |value| {
            value.as_string_bytes().unwrap_or(b"")
        });
        let mut inner = context.clone();
        let variable = inner.define_local(name)?;
        let body = Box::new(Expression::parse(body, &inner)?);
        let limit = limit
            .map(|value| Expression::parse(value, context).map(Box::new))
            .transpose()?;
        Ok(Self {
            operator: if map { Operator::Map } else { Operator::Filter },
            variable,
            variable_name: name.into(),
            accumulator: None,
            input,
            body,
            initial: None,
            limit,
        })
    }

    fn parse_reduce(operand: &Bson, context: &Context) -> Result<Self> {
        let fields = operand
            .as_document()
            .ok_or_else(|| error(40075, "$reduce requires an object"))?;
        let mut inner = context.clone();
        let variable = inner.define_local("this")?;
        let accumulator = inner.define_local("value")?;
        let (mut input, mut initial, mut body) = (None, None, None);
        for (name, value) in fields {
            match name.as_str() {
                Some("input") => input = Some(Box::new(Expression::parse(value, context)?)),
                Some("initialValue") => {
                    initial = Some(Box::new(Expression::parse(value, context)?))
                }
                Some("in") => body = Some(Box::new(Expression::parse(value, &inner)?)),
                _ => return Err(error(40076, "unknown $reduce argument")),
            }
        }
        let input = input.ok_or_else(|| error(40077, "$reduce requires input"))?;
        let initial = initial.ok_or_else(|| error(40078, "$reduce requires initialValue"))?;
        let body = body.ok_or_else(|| error(40079, "$reduce requires in"))?;
        Ok(Self {
            operator: Operator::Reduce,
            variable,
            variable_name: "this".into(),
            accumulator: Some(accumulator),
            input,
            body,
            initial: Some(initial),
            limit: None,
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.input = Box::new(self.input.optimize_tracking(classic)?);
        self.initial = self
            .initial
            .map(|value| value.optimize_tracking(classic).map(Box::new))
            .transpose()?;
        self.body = Box::new(self.body.optimize_tracking(classic)?);
        self.limit = self
            .limit
            .map(|value| value.optimize_tracking(classic).map(Box::new))
            .transpose()?;
        Ok(self)
    }

    pub fn evaluate(&self, outer: &Scope<'_>) -> Result<Option<Value>> {
        let Some(input) = self
            .input
            .eval(outer, None)?
            .filter(|value| !value.is_nullish())
        else {
            return Ok(Some(Value::null()));
        };
        let Data::Array(values) = input.data() else {
            let code = match self.operator {
                Operator::Map => 16883,
                Operator::Filter => 28651,
                Operator::Reduce => 40080,
            };
            return Err(error(code, "array iteration input must be an array"));
        };
        if self.operator != Operator::Reduce && values.is_empty() {
            return Ok(Some(input));
        }
        let limit = self
            .limit
            .as_ref()
            .map(|expr| expr.eval(outer, None))
            .transpose()?
            .flatten();
        let limit = match limit.filter(|value| !value.is_nullish()) {
            None => None,
            Some(value) => {
                let count = value
                    .scalar()
                    .map(crate::key::numeric_integer)
                    .transpose()?
                    .flatten()
                    .and_then(|count| i32::try_from(count).ok())
                    .ok_or_else(|| error(327391, "$filter limit requires a 32-bit integer"))?;
                if count <= 0 {
                    return Err(error(327392, "$filter limit must be positive"));
                }
                Some(count as usize)
            }
        };
        let mut accumulated = self
            .initial
            .as_ref()
            .map(|expr| expr.eval(outer, None))
            .transpose()?
            .flatten();
        let constants = HashSet::new();
        let mut frame = Frame {
            values: HashMap::with_capacity(2),
            constants: &constants,
            parent: outer.frame,
        };
        let mut output = Vec::new();
        let mut bytes = 0usize;
        let mut depth_interval = 16usize;
        let mut previous_depth = None;
        for (index, value) in values.iter().enumerate() {
            frame
                .values
                .insert(self.variable, Binding::Value(Some(value.clone())));
            if let Some(id) = self.accumulator {
                frame.values.insert(id, Binding::Value(accumulated.clone()));
            }
            let inner = Scope {
                root: outer.root,
                frame: Some(&frame),
            };
            let evaluated = self.body.eval(&inner, None)?;
            match self.operator {
                Operator::Map => {
                    let evaluated = evaluated.unwrap_or_else(Value::null);
                    bytes = bytes.saturating_add(evaluated.expression_memory(true));
                    if bytes > MEMORY_LIMIT {
                        return Err(error(
                            146,
                            "$map would use too much memory and cannot spill",
                        ));
                    }
                    output.push(evaluated);
                }
                Operator::Filter => {
                    if control::truthy(evaluated.as_ref())? {
                        output.push(value.clone());
                        if limit == Some(output.len()) {
                            break;
                        }
                    }
                }
                Operator::Reduce => {
                    accumulated = evaluated;
                    if let Some(value) = &accumulated {
                        if value.expression_memory(true) > MEMORY_LIMIT {
                            return Err(error(146, "$reduce exceeds its memory limit"));
                        }
                        if index % depth_interval == 0
                            && matches!(value.data(), Data::Array(_) | Data::Object { .. })
                        {
                            let depth = checked_depth(value)?;
                            if previous_depth == Some(depth) {
                                depth_interval = depth_interval.saturating_mul(2);
                            }
                            previous_depth = Some(depth);
                        }
                    }
                }
            }
        }
        Ok(if self.operator == Operator::Reduce {
            accumulated
        } else {
            Some(Value::array(output))
        })
    }
}

// Value::depth in the reference visits every field, including uncached BSON.
// Empty containers and scalars have depth zero. Memoization bounds shared DAGs.
fn checked_depth(root: &Value) -> Result<usize> {
    let mut depths = HashMap::new();
    let mut pending = vec![(root, false)];
    while let Some((value, visited)) = pending.pop() {
        if depths.contains_key(&value.identity()) {
            continue;
        }
        let children = match value.data() {
            Data::Array(values) => values.iter().collect::<Vec<_>>(),
            Data::Object { fields, .. } => {
                value.enable_cursor_cache();
                for (name, _) in fields {
                    value.cache_field(name);
                }
                fields.iter().map(|(_, child)| child).collect()
            }
            Data::Missing | Data::Scalar(_) => Vec::new(),
        };
        if !visited && !children.is_empty() {
            pending.push((value, true));
            pending.extend(children.into_iter().map(|child| (child, false)));
            continue;
        }
        let depth = children
            .iter()
            .map(|child| depths[&child.identity()] + 1)
            .max()
            .unwrap_or(0);
        if depth >= 400 {
            return Err(error(15, "$reduce accumulator exceeds the nesting limit"));
        }
        depths.insert(value.identity(), depth);
    }
    Ok(depths[&root.identity()])
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        9 => "FailedToParse",
        15 => "Overflow",
        146 => "ExceededMemoryLimit",
        323 => "APIStrictError",
        16878 => "Location16878",
        16879 => "Location16879",
        16880 => "Location16880",
        16882 => "Location16882",
        16883 => "Location16883",
        28646 => "Location28646",
        28647 => "Location28647",
        28648 => "Location28648",
        28650 => "Location28650",
        28651 => "Location28651",
        327391 => "Location327391",
        327392 => "Location327392",
        40075 => "Location40075",
        40076 => "Location40076",
        40077 => "Location40077",
        40078 => "Location40078",
        40079 => "Location40079",
        40080 => "Location40080",
        _ => unreachable!("registered array iteration error"),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(text: &str) -> bson::Document {
        let bytes = text
            .as_bytes()
            .chunks_exact(2)
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn iteration_caches_and_storage_match_reference_memory() {
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/iteration_expression_memory.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let root = Value::from_document(decode(parts[0])).unwrap();
            root.enable_cursor_cache();
            let expression =
                Expression::parse(decode(parts[1]).get("v").unwrap(), &Context::default())
                    .unwrap()
                    .optimize()
                    .unwrap();
            let value = expression.evaluate(&root, None).unwrap();
            let mut actual = bson::Document::new();
            if let Some(value) = &value {
                actual.insert("r", value.materialize(crate::MAX_BSON_BYTES).unwrap());
            }
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                crate::codec::encode(&decode(parts[3])).unwrap(),
                "row {index}"
            );
            let value = value.unwrap_or_else(Value::null);
            let expected = parts[2].parse::<usize>().unwrap();
            for output in [
                value.clone(),
                value.owned(),
                crate::expression_value::storage::decode(
                    &crate::expression_value::storage::serialize(&value).unwrap(),
                )
                .unwrap(),
            ] {
                let actual = output.expression_memory(true);
                if actual != expected {
                    differences.push((index, actual, expected));
                }
            }
        }
        assert!(
            differences.is_empty(),
            "{} allocation differences; first {:?}",
            differences.len(),
            &differences[..differences.len().min(8)]
        );
    }
}
