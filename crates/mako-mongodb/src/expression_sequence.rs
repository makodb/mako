//! Array concatenation, reversal and integer range construction.
use super::Scope;
use super::{Context, Expression};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Concat,
    Reverse,
    Range,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operands: Vec<Expression>,
    pub classic: bool,
    pub group_key: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::Concat => "$concatArrays",
            Operator::Reverse => "$reverseArray",
            Operator::Range => "$range",
        }
    }

    pub fn parse(operator: &str, value: &Bson, context: &Context) -> Result<Self> {
        let operator = match operator {
            "$concatArrays" => Operator::Concat,
            "$reverseArray" => Operator::Reverse,
            "$range" => Operator::Range,
            _ => unreachable!("sequence operators are dispatched explicitly"),
        };
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?;
        match operator {
            Operator::Range if !(2..=3).contains(&operands.len()) => {
                return Err(error(28667, "$range requires two or three arguments"));
            }
            Operator::Reverse if operands.len() != 1 => {
                return Err(error(16020, "$reverseArray requires one argument"));
            }
            _ => (),
        }
        Ok(Self {
            operator,
            operands,
            classic: true,
            group_key: false,
        })
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operands = self
            .operands
            .into_iter()
            .map(|value| value.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        if self.operator != Operator::Concat || self.is_constant() {
            return Ok(self);
        }
        let mut pending = std::mem::take(&mut self.operands);
        pending.reverse();
        let mut constants = Vec::new();
        while let Some(operand) = pending.pop() {
            match operand {
                Expression::Constant(_) | Expression::Remove => constants.push(operand),
                Expression::Sequence(function) if function.operator == Operator::Concat => {
                    pending.extend(function.operands.into_iter().rev());
                }
                operand => {
                    self.flush_constants(&mut constants)?;
                    self.operands.push(operand);
                }
            }
        }
        self.flush_constants(&mut constants)?;
        Ok(self)
    }

    fn flush_constants(&mut self, constants: &mut Vec<Expression>) -> Result<()> {
        let constants = std::mem::take(constants);
        if constants.len() > 1 {
            let value = Self {
                operator: Operator::Concat,
                operands: constants,
                classic: true,
                group_key: false,
            }
            .concat(&Scope::new(&Value::object(Vec::new())))?;
            self.operands.push(Expression::Constant(value));
        } else {
            self.operands.extend(constants);
        }
        Ok(())
    }

    pub fn known_missing_initializer(&self) -> bool {
        self.operator == Operator::Concat
            && self.operands.first().is_some_and(|operand| match operand {
                Expression::Constant(value) => value.is_nullish(),
                Expression::Math(function) => function.known_missing_initializer(),
                Expression::BinaryMath(function) => function.known_missing_initializer(),
                Expression::Rounding(function) => function.known_missing_initializer(),
                Expression::Sequence(function) => function.known_missing_initializer(),
                _ => false,
            })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        Ok(Some(match self.operator {
            Operator::Concat => self.concat(root)?,
            Operator::Range => return self.range(root),
            Operator::Reverse => {
                let Some(value) = self.operands[0]
                    .eval(root, None)?
                    .filter(|value| !value.is_nullish())
                else {
                    return Ok(Some(Value::null()));
                };
                let Data::Array(values) = value.data() else {
                    return Err(error(
                        if self.classic { 34435 } else { 7158002 },
                        "$reverseArray requires an array",
                    ));
                };
                if self.classic && values.len() < 2 {
                    value
                } else {
                    Value::array(values.iter().rev().cloned().collect())
                }
            }
        }))
    }

    fn concat(&self, root: &Scope<'_>) -> Result<Value> {
        let mut result = Vec::new();
        let mut bytes = 0usize;
        let mut sizes = HashMap::new();
        let mut append = |value: &Value| -> Result<()> {
            let Data::Array(values) = value.data() else {
                unreachable!("concat input was validated");
            };
            for value in values {
                let size = *sizes
                    .entry(value.identity())
                    .or_insert_with(|| value.expression_memory(self.classic));
                bytes = bytes.saturating_add(size);
                if bytes > i32::MAX as usize {
                    return Err(memory_limit("$concatArrays exceeds its memory limit"));
                }
                result.push(value.clone());
            }
            Ok(())
        };
        if self.classic {
            for operand in &self.operands {
                let Some(value) = operand
                    .eval(root, None)?
                    .filter(|value| !value.is_nullish())
                else {
                    return Ok(Value::null());
                };
                if !matches!(value.data(), Data::Array(_)) {
                    return Err(error(28664, "$concatArrays requires arrays"));
                }
                append(&value)?;
            }
        } else {
            // The newer executor binds children right to left, then appends
            // arrays left to right before deciding a null or type-error result.
            let values = self
                .operands
                .iter()
                .rev()
                .map(|operand| operand.eval(root, None))
                .collect::<Result<Vec<_>>>()?;
            for value in values.iter().rev() {
                let Some(value) = value
                    .as_ref()
                    .filter(|value| matches!(value.data(), Data::Array(_)))
                else {
                    if values
                        .iter()
                        .any(|value| value.as_ref().is_none_or(Value::is_nullish))
                    {
                        return Ok(Value::null());
                    }
                    return Err(error(7158000, "$concatArrays requires arrays"));
                };
                append(value)?;
            }
        }
        Ok(Value::array(result))
    }

    fn range(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        if !self.classic {
            return self.newer_range(root);
        }
        let start_value = self.operands[0].eval(root, None)?;
        let end_value = self.operands[1].eval(root, None)?;
        let start = integer(numeric(start_value.as_ref(), 34443)?, 34444)?;
        let end = integer(numeric(end_value.as_ref(), 34445)?, 34446)?;
        let step_value = match self.operands.get(2) {
            Some(value) => value.eval(root, None)?,
            None => Some(Value::int32(1)),
        };
        let step = integer(numeric(step_value.as_ref(), 34447)?, 34448)?;
        make_range(
            start,
            end,
            step,
            start_value.as_ref().unwrap().memory(),
            34449,
        )
        .map(Some)
    }

    fn newer_range(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        let default = Expression::Constant(Value::int32(1));
        let operands = [
            &self.operands[0],
            &self.operands[1],
            self.operands.get(2).unwrap_or(&default),
        ];
        let uses = range_uses(&operands, self.group_key);
        let mut values: [Option<Option<Value>>; 3] = [None, None, None];
        for index in 0..3 {
            if uses[index] > 1 {
                values[index] = Some(operands[index].eval(root, None)?);
            }
        }
        // An argument referenced only once after constant propagation is
        // evaluated at its numeric check, rather than in an outer binding.
        for index in 0..3 {
            if values[index].is_none() {
                values[index] = Some(operands[index].eval(root, None)?);
            }
            let Some(value) = values[index].as_ref().unwrap().as_ref() else {
                return Ok(None);
            };
            numeric(Some(value), 7157711 + index as i32)?;
        }
        let mut integers = [0; 3];
        for index in 0..3 {
            integers[index] = integer(
                values[index]
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .scalar()
                    .unwrap(),
                7157714 + index as i32,
            )?;
        }
        make_range(integers[0], integers[1], integers[2], 9, 7157717).map(Some)
    }
}

// Count argument uses in the validation tree before its first constant failure.
// Reused arguments retain eager bindings; single uses move into the conditionals.
fn range_uses(operands: &[&Expression; 3], group_key: bool) -> [usize; 3] {
    // Accumulator lowering retains the inner bindings already visited before
    // substituting a constant start. Group-key projections simplify again.
    if !group_key && matches!(operands[0], Expression::Constant(_) | Expression::Remove) {
        return [2; 3];
    }
    let mut uses = [0; 3];
    for phase in 0..2 {
        for (index, operand) in operands.iter().enumerate() {
            let fails = match operand {
                // isNumber(Nothing) leaves an unresolved conditional. Its
                // int32 conversion is known to fail in the later checks.
                Expression::Remove => phase == 1,
                Expression::Constant(value) => {
                    let scalar = value
                        .scalar()
                        .filter(|value| crate::compare::rank(value) == 10);
                    scalar.is_none_or(|value| {
                        phase == 1 && integer(value, 7157714 + index as i32).is_err()
                    })
                }
                _ => {
                    uses[index] += 1;
                    false
                }
            };
            if fails {
                return uses;
            }
        }
    }
    uses
}

fn make_range(
    mut current: i64,
    end: i64,
    step: i64,
    element_bytes: usize,
    zero_code: i32,
) -> Result<Value> {
    if step == 0 {
        return Err(error(zero_code, "$range requires a nonzero step"));
    }
    let steps = (end - current) / step;
    let length = if steps >= 0 { 1 + steps as usize } else { 0 };
    if 24usize.saturating_add(length.saturating_mul(element_bytes)) >= 100 * 1024 * 1024 {
        return Err(memory_limit("$range exceeds its memory limit"));
    }
    let mut values = Vec::new();
    while if step > 0 {
        current < end
    } else {
        current > end
    } {
        if values.len().is_multiple_of(1024) {
            crate::session_cache::check_interrupt()?;
        }
        values.push(Value::int32(current as i32));
        current += step;
    }
    Ok(Value::array(values))
}

fn numeric(value: Option<&Value>, code: i32) -> Result<&Bson> {
    value
        .and_then(Value::scalar)
        .filter(|value| crate::compare::rank(value) == 10)
        .ok_or_else(|| error(code, "$range requires numeric arguments"))
}

fn integer(value: &Bson, code: i32) -> Result<i64> {
    crate::key::numeric_integer(value)?
        .and_then(|value| i32::try_from(value).ok())
        .map(i64::from)
        .ok_or_else(|| error(code, "$range requires 32-bit integers"))
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16020 => "Location16020",
        28664 => "Location28664",
        28667 => "Location28667",
        34435 => "Location34435",
        34443 => "Location34443",
        34444 => "Location34444",
        34445 => "Location34445",
        34446 => "Location34446",
        34447 => "Location34447",
        34448 => "Location34448",
        34449 => "Location34449",
        7157711 => "Location7157711",
        7157712 => "Location7157712",
        7157713 => "Location7157713",
        7157714 => "Location7157714",
        7157715 => "Location7157715",
        7157716 => "Location7157716",
        7157717 => "Location7157717",
        7158000 => "Location7158000",
        7158002 => "Location7158002",
        _ => unreachable!("registered sequence error"),
    };
    Error::new(code, name, message)
}

fn memory_limit(message: &str) -> Error {
    Error::new(146, "ExceededMemoryLimit", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_container_allocation_matches_captured_reference() {
        for line in include_str!("../tests/fixtures/array_reverse_memory.tsv").lines() {
            if line.starts_with('#') {
                continue;
            }
            let columns: Vec<_> = line.split('\t').collect();
            let bytes = columns[0]
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let root = Value::from_document(crate::codec::decode(&bytes).unwrap()).unwrap();
            for classic in [true, false] {
                let mut function = Function::parse(
                    "$reverseArray",
                    &Bson::String("$v".into()),
                    &Context::default(),
                )
                .unwrap();
                function.classic = classic;
                let value = function.evaluate(&Scope::new(&root)).unwrap().unwrap();
                assert_eq!(
                    value.expression_memory(classic),
                    columns[if classic { 1 } else { 2 }]
                        .parse::<usize>()
                        .unwrap(),
                    "{line}"
                );
            }
        }
    }
}
