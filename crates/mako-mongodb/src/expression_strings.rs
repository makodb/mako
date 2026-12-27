//! Concatenation, splitting and ASCII case conversion for BSON expressions.
use super::{string_format as formatting, Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Concat,
    Split,
    Compare,
    Lower,
    Upper,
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
            Operator::Concat => "$concat",
            Operator::Split => "$split",
            Operator::Compare => "$strcasecmp",
            Operator::Lower => "$toLower",
            Operator::Upper => "$toUpper",
        }
    }

    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let operator = match name {
            "$concat" => Operator::Concat,
            "$split" => Operator::Split,
            "$strcasecmp" => Operator::Compare,
            "$toLower" => Operator::Lower,
            "$toUpper" => Operator::Upper,
            _ => unreachable!("registered string expression"),
        };
        let values = match value {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        };
        let operands = values
            .iter()
            .map(|value| Expression::parse(value, context))
            .collect::<Result<Vec<_>>>()?;
        let arity = match operator {
            Operator::Concat => None,
            Operator::Split | Operator::Compare => Some(2),
            _ => Some(1),
        };
        if arity.is_some_and(|arity| arity != operands.len()) {
            return Err(error(
                16020,
                "incorrect number of string expression arguments",
            ));
        }
        Ok(Self {
            operator,
            operands,
            classic: true,
            group_key: false,
        })
    }

    pub fn requires_classic(&self) -> bool {
        matches!(self.operator, Operator::Split | Operator::Compare)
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
                Expression::Strings(function) if function.operator == Operator::Concat => {
                    pending.extend(function.operands.into_iter().rev())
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

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        match self.operator {
            Operator::Concat => self.concat(root),
            Operator::Split => self.split(root),
            Operator::Compare => {
                let left = self.operands[0].eval(root, None)?;
                let right = self.operands[1].eval(root, None)?;
                let left = formatting::coerce_bytes(left.as_ref(), true)?.to_ascii_uppercase();
                let right = formatting::coerce_bytes(right.as_ref(), true)?.to_ascii_uppercase();
                Value::from_bson(Bson::Int32(match left.cmp(&right) {
                    std::cmp::Ordering::Less => -1,
                    std::cmp::Ordering::Equal => 0,
                    std::cmp::Ordering::Greater => 1,
                }))
            }
            Operator::Lower | Operator::Upper => {
                let input = self.operands[0].eval(root, None)?;
                let mut text = formatting::coerce_bytes(input.as_ref(), self.classic)?;
                if self.operator == Operator::Lower {
                    text.make_ascii_lowercase();
                } else {
                    text.make_ascii_uppercase();
                }
                Value::from_bson(Bson::from_string_bytes(text))
            }
        }
    }

    fn concat(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic && self.known_missing_initializer() {
            return Ok(Value::null());
        }
        let mut text = Vec::new();
        let mut append = |value: &Value| -> Result<()> {
            let Some(value) = value.scalar().and_then(Bson::as_string_bytes) else {
                let message = if self.classic {
                    format!(
                        "$concat only supports strings, not {}",
                        super::inspection::type_name(Some(value))
                    )
                } else {
                    "$concat requires strings".into()
                };
                return Err(error(if self.classic { 16702 } else { 7158201 }, &message));
            };
            if text.len().saturating_add(value.len()) > 125 * 1024 * 1024 {
                return Err(error(13548, "string exceeds buffer size limit"));
            }
            text.extend_from_slice(value);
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
                append(&value)?;
            }
        } else {
            let uses = self.native_uses();
            let mut values = vec![None; self.operands.len()];
            // Group-key lowering can inline a binding used only in a branch.
            // Accumulator inputs retain the earlier eager bindings.
            for index in (0..self.operands.len()).rev() {
                if !self.group_key || uses[index] > 1 {
                    values[index] = Some(self.operands[index].eval(root, None)?);
                }
            }
            for (index, value) in values.iter_mut().enumerate() {
                if value.is_none() {
                    *value = Some(self.operands[index].eval(root, None)?);
                }
                if value
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .is_none_or(Value::is_nullish)
                {
                    return Ok(Value::null());
                }
            }
            if values.iter().any(|value| {
                !matches!(
                    value.as_ref().unwrap().as_ref().unwrap().scalar(),
                    Some(Bson::String(_) | Bson::RawString(_))
                )
            }) {
                return Err(error(7158201, "$concat requires strings"));
            }
            for value in &values {
                append(value.as_ref().unwrap().as_ref().unwrap())?;
            }
        }
        if self.classic && text.len() >= crate::MAX_BSON_BYTES {
            return Err(error(
                16493,
                &format!(
                    "RCString too large. Requires size={} < limit={}",
                    text.len(),
                    crate::MAX_BSON_BYTES,
                ),
            ));
        }
        Value::from_bson(Bson::from_string_bytes(text))
    }

    fn native_uses(&self) -> Vec<usize> {
        let mut null_uses = vec![0; self.operands.len()];
        let null = boolean_uses(&self.operands, &mut null_uses, false);
        if null == Some(true) {
            return vec![0; self.operands.len()];
        }
        let mut string_uses = vec![0; self.operands.len()];
        let strings = boolean_uses(&self.operands, &mut string_uses, true);
        null_uses
            .iter()
            .zip(string_uses)
            .map(|(null, string)| null + string + usize::from(strings != Some(false)))
            .collect()
    }

    pub fn known_missing_initializer(&self) -> bool {
        self.operator == Operator::Concat && self.operands.first().is_some_and(known_null)
    }

    fn split(&self, root: &Scope<'_>) -> Result<Value> {
        let input = self.operands[0].eval(root, None)?;
        let separator = self.operands[1].eval(root, None)?;
        let (Some(input), Some(separator)) = (input, separator) else {
            return Ok(Value::null());
        };
        // Explicit BSON null is a type error for either string operand.
        let absent = |v: &Value| v.is_missing() || matches!(v.scalar(), Some(Bson::Undefined));
        if absent(&input) || absent(&separator) {
            return Ok(Value::null());
        }
        let Some(input) = input.scalar().and_then(Bson::as_string_bytes) else {
            return Err(error(40085, "$split requires a string input"));
        };
        let Some(separator) = separator.scalar().and_then(Bson::as_string_bytes) else {
            return Err(error(40086, "$split requires a string separator"));
        };
        if separator.is_empty() {
            return Err(error(40087, "$split requires a nonempty separator"));
        }
        let mut parts = Vec::new();
        let mut remaining = input;
        while let Some(index) = formatting::find_bytes(remaining, separator) {
            parts.push(Value::from_bson(Bson::from_string_bytes(
                remaining[..index].to_vec(),
            ))?);
            remaining = &remaining[index + separator.len()..];
        }
        parts.push(Value::from_bson(Bson::from_string_bytes(
            remaining.to_vec(),
        ))?);
        Ok(Value::array(parts))
    }
}

pub(super) fn known_null(operand: &Expression) -> bool {
    match operand {
        Expression::Constant(value) => value.is_nullish(),
        Expression::Math(function) => function.known_missing_initializer(),
        Expression::BinaryMath(function) => function.known_missing_initializer(),
        Expression::Rounding(function) => function.known_missing_initializer(),
        Expression::Strings(function) => function.known_missing_initializer(),
        Expression::StringPositions(function) => function.known_null_result(),
        Expression::Trim(function) => function.known_null_result(),
        Expression::Replace(function) => function.known_null_result(),
        Expression::Regex(function) => function.known_null_result(),
        Expression::UnaryMath(function) => function.known_null_result(),
        _ => false,
    }
}

fn boolean_uses(operands: &[Expression], uses: &mut [usize], string_check: bool) -> Option<bool> {
    if operands.is_empty() {
        return Some(string_check);
    }
    if operands.len() == 1 {
        if known_null(&operands[0]) {
            return Some(!string_check);
        }
        if let Expression::Constant(value) = &operands[0] {
            return Some(string_check && value.scalar().and_then(Bson::as_string_bytes).is_some());
        }
        uses[0] += 1;
        return None;
    }
    let middle = operands.len() / 2;
    let (left_uses, right_uses) = uses.split_at_mut(middle);
    let left = boolean_uses(&operands[..middle], left_uses, string_check);
    if left == Some(!string_check) {
        return left;
    }
    let right = boolean_uses(&operands[middle..], right_uses, string_check);
    if left == Some(string_check) {
        right
    } else {
        None
    }
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16020 => "Location16020",
        16702 => "Location16702",
        16493 => "Location16493",
        40085 => "Location40085",
        40086 => "Location40086",
        40087 => "Location40087",
        7158201 => "Location7158201",
        13548 => "Location13548",
        _ => unreachable!("registered string error"),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_requires_two_strings_for_constants_and_fields() -> Result<()> {
        use bson::{bson, doc};

        for constant in [true, false] {
            let evaluate = |text: Bson, delimiter: Bson| -> Result<Bson> {
                let expr = if constant {
                    bson!({"$split": [text.clone(), delimiter.clone()]})
                } else {
                    bson!({"$split": ["$s", "$d"]})
                };
                let parsed = Expression::parse(&expr, &Context::default())?.optimize()?;
                let row = Value::from_document(doc! {"s": text, "d": delimiter})?;
                parsed.evaluate(&row, None)?.unwrap().materialize(1024)
            };
            for bad in [Bson::Null, Bson::Int32(7)] {
                assert_eq!(evaluate(bad.clone(), ".".into()).unwrap_err().code, 40085);
                assert_eq!(evaluate("abc".into(), bad).unwrap_err().code, 40086);
            }
            assert_eq!(
                evaluate("🚀A🚀🚀b🚀".into(), "🚀".into())?,
                bson!(["", "A", "", "b", ""])
            );
        }
        Ok(())
    }

    fn decode(hex: &str) -> bson::Document {
        let bytes: Vec<_> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn string_allocation_and_storage_match_captured_reference() {
        for line in include_str!("../tests/fixtures/string_memory.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let columns: Vec<_> = line.split('\t').collect();
            let root = Value::from_document(decode(columns[0])).unwrap();
            root.enable_cursor_cache();
            let mut expression =
                Expression::parse(decode(columns[1]).get("v").unwrap(), &Context::default())
                    .unwrap();
            let mut classic = columns[2] == "classic";
            expression = expression.optimize_for_group(&mut classic).unwrap();
            expression.configure_group_execution(classic);
            if columns[2] == "key" {
                expression.configure_group_key();
            }
            let value = expression.evaluate(&root, None).unwrap().unwrap();
            let restored = crate::expression_value::storage::decode(
                &crate::expression_value::storage::serialize(&value).unwrap(),
            )
            .unwrap();
            for output in [value.clone(), value.owned(), restored] {
                assert_eq!(
                    output.expression_memory(classic),
                    columns[3].parse::<usize>().unwrap(),
                    "{line}"
                );
            }
        }
    }
}
