//! String replacement with ordered argument validation and byte matching.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    all: bool,
    pub operands: Vec<Expression>,
    pub classic: bool,
    pub group_key: bool,
}

impl Function {
    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let fields = value.as_document().ok_or_else(|| error(51751))?;
        let mut input = None;
        let mut find = None;
        let mut replacement = None;
        for (name, value) in fields {
            match name.as_str() {
                Some("input") => input = Some(Expression::parse(value, context)?),
                Some("find") => find = Some(Expression::parse(value, context)?),
                Some("replacement") => replacement = Some(Expression::parse(value, context)?),
                _ => return Err(error(51750)),
            }
        }
        Ok(Self {
            all: name == "$replaceAll",
            operands: vec![
                input.ok_or_else(|| error(51749))?,
                find.ok_or_else(|| error(51748))?,
                replacement.ok_or_else(|| error(51747))?,
            ],
            classic: true,
            group_key: false,
        })
    }

    pub fn name(&self) -> &'static str {
        if self.all {
            "$replaceAll"
        } else {
            "$replaceOne"
        }
    }

    pub fn requires_classic(&self) -> bool {
        self.all
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operands = self
            .operands
            .into_iter()
            .map(|operand| operand.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        // The classic replacement expression optimizes its children without
        // folding itself, even when every argument is constant.
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let simplifies_bindings = self.group_key || self.simplifies_native_bindings();
        if !self.classic && !self.all && simplifies_bindings {
            // A known type failure makes later bindings unused. Group-key
            // rewriting and nested null simplification remove those bindings;
            // preceding dynamic operands still evaluate before the failure.
            if let Some(index) = self.operands.iter().position(|operand| {
                matches!(operand, Expression::Constant(value)
                    if !value.is_nullish() && value.scalar().and_then(Bson::as_string_bytes).is_none())
            }) {
                for operand in &self.operands[..index] {
                    operand.eval(root, None)?;
                }
                return Err(error(7158302));
            }
        }
        let values = self
            .operands
            .iter()
            .map(|operand| operand.eval(root, None))
            .collect::<Result<Vec<_>>>()?;
        let mut strings = Vec::with_capacity(3);
        for (index, value) in values.iter().enumerate() {
            let text = match value.as_ref().filter(|value| !value.is_nullish()) {
                None => None,
                Some(value) => match value.scalar().and_then(Bson::as_string_bytes) {
                    Some(text) => Some(text),
                    _ => {
                        return Err(error(if self.classic || self.all {
                            51746 - index as i32
                        } else {
                            7158302
                        }))
                    }
                },
            };
            strings.push(text);
        }
        let [Some(input), Some(find), Some(replacement)] = strings.as_slice() else {
            return Ok(Value::null());
        };
        if self.all {
            return replace_all(input, find, replacement);
        }
        let Some(start) = super::string_format::find_bytes(input, find) else {
            if self.classic && input.len() >= crate::MAX_BSON_BYTES {
                return Err(error(16493));
            }
            return Ok(values[0].clone().unwrap());
        };
        let length = input
            .len()
            .saturating_sub(find.len())
            .saturating_add(replacement.len());
        if length > 125 * 1024 * 1024 {
            return Err(error(13548));
        }
        if self.classic && length >= crate::MAX_BSON_BYTES {
            return Err(error(16493));
        }
        let mut text = Vec::with_capacity(length);
        text.extend_from_slice(&input[..start]);
        text.extend_from_slice(replacement);
        text.extend_from_slice(&input[start + find.len()..]);
        Value::from_bson(Bson::from_string_bytes(text))
    }

    fn simplifies_native_bindings(&self) -> bool {
        // A child rewrite can expose unused outer bindings even when the
        // nested replacement still has dynamic type checks of its own.
        self.operands.iter().any(|operand| {
            (!matches!(operand, Expression::Constant(_)) && super::strings::known_null(operand))
                || matches!(operand, Expression::Replace(function) if function.simplifies_native_bindings())
                || matches!(operand, Expression::Regex(function) if function.known_default_result())
        })
    }

    pub fn known_null_result(&self) -> bool {
        if self.all {
            return false;
        }
        // Native lowering can prove the null result after every type check
        // becomes constant. Classic child-only optimization still retains the
        // replacement expression and its deferred evaluation.
        let mut null = false;
        for operand in &self.operands {
            if super::strings::known_null(operand) {
                null = true;
            } else if !matches!(operand, Expression::Constant(value)
                if value.scalar().and_then(Bson::as_string_bytes).is_some())
            {
                return false;
            }
        }
        null
    }
}

fn replace_all(input: &[u8], find: &[u8], replacement: &[u8]) -> Result<Value> {
    let matches = if find.is_empty() {
        input.len().saturating_add(1)
    } else {
        let mut remaining = input;
        let mut count = 0;
        while let Some(start) = super::string_format::find_bytes(remaining, find) {
            count += 1;
            remaining = &remaining[start + find.len()..];
        }
        count
    };
    let length = input
        .len()
        .saturating_sub(matches.saturating_mul(find.len()))
        .saturating_add(matches.saturating_mul(replacement.len()));
    // The builder limit applies before construction of the classic string
    // value. Count the result first so a failing expression needs no large buffer.
    if length > 125 * 1024 * 1024 {
        return Err(error(13548));
    }
    if length >= crate::MAX_BSON_BYTES {
        return Err(error(16493));
    }
    let mut text = Vec::with_capacity(length);
    if find.is_empty() {
        // Empty matches occur at byte boundaries, including inside UTF-8.
        for byte in input {
            text.extend_from_slice(replacement);
            text.push(*byte);
        }
        text.extend_from_slice(replacement);
    } else {
        let mut remaining = input;
        while let Some(start) = super::string_format::find_bytes(remaining, find) {
            text.extend_from_slice(&remaining[..start]);
            text.extend_from_slice(replacement);
            remaining = &remaining[start + find.len()..];
        }
        text.extend_from_slice(remaining);
    }
    Value::from_bson(Bson::from_string_bytes(text))
}

fn error(code: i32) -> Error {
    let name = match code {
        51751 => "Location51751",
        51750 => "Location51750",
        51749 => "Location51749",
        51748 => "Location51748",
        51747 => "Location51747",
        51746 => "Location51746",
        51745 => "Location51745",
        51744 => "Location51744",
        7158302 => "Location7158302",
        16493 => "Location16493",
        13548 => "Location13548",
        _ => unreachable!("registered replacement error"),
    };
    Error::new(
        code,
        name,
        "invalid replacement expression argument or result",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(hex: &str) -> bson::Document {
        let bytes: Vec<_> = hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn replacement_matches_captured_bson_and_bindings() {
        check_captured(include_str!("../tests/fixtures/replace_one.tsv"));
    }

    #[test]
    fn all_replacement_matches_captured_bson_and_bindings() {
        check_captured(include_str!("../tests/fixtures/replace_all.tsv"));
    }

    fn check_captured(fixtures: &str) {
        for line in fixtures.lines().filter(|line| !line.starts_with('#')) {
            let columns: Vec<_> = line.split('\t').collect();
            let root = Value::from_document(decode(columns[0])).unwrap();
            let expression =
                Expression::parse(decode(columns[1]).get("r").unwrap(), &Context::default())
                    .unwrap();
            let result = (|| -> Result<Option<Value>> {
                let mut classic = columns[2] == "aggregate";
                let mut expression = expression.optimize_for_group(&mut classic)?;
                expression.configure_group_execution(classic);
                if columns[2] == "group_key" {
                    expression.configure_group_key();
                }
                expression.evaluate(&root, None)
            })();
            if let Some(code) = columns[3].strip_prefix("error:") {
                assert_eq!(
                    result.err().unwrap().code,
                    code.parse::<i32>().unwrap(),
                    "{line}"
                );
            } else {
                let result = result
                    .unwrap()
                    .unwrap()
                    .materialize(crate::MAX_BSON_BYTES)
                    .unwrap();
                assert_eq!(
                    crate::codec::encode(&bson::doc! {"r": result}).unwrap(),
                    crate::codec::encode(&decode(columns[3])).unwrap(),
                    "{line}"
                );
            }
        }
    }
}
