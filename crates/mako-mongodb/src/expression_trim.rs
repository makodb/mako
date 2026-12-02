//! Trimming uses MongoDB's whitespace set and preserves argument evaluation order.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;
use std::collections::HashSet;

#[derive(Clone)]
pub(crate) struct Function {
    name: &'static str,
    pub input: Expression,
    pub chars: Option<Expression>,
    pub classic: bool,
    pub group_key: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        self.name
    }

    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let name = match name {
            "$trim" => "$trim",
            "$ltrim" => "$ltrim",
            "$rtrim" => "$rtrim",
            _ => unreachable!("registered trim expression"),
        };
        let fields = value.as_document().ok_or_else(|| error(50696))?;
        let mut input = None;
        let mut chars = None;
        for (name, value) in fields {
            match name.as_str() {
                "input" => input = Some(Expression::parse(value, context)?),
                "chars" => chars = Some(Expression::parse(value, context)?),
                _ => return Err(error(50694)),
            }
        }
        Ok(Self {
            name,
            input: input.ok_or_else(|| error(50695))?,
            chars,
            classic: true,
            group_key: false,
        })
    }

    pub fn is_constant(&self) -> bool {
        self.input.is_constant() && self.chars.as_ref().is_none_or(Expression::is_constant)
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.input = self.input.optimize_tracking(classic)?;
        self.chars = self
            .chars
            .map(|chars| chars.optimize_tracking(classic))
            .transpose()?;
        Ok(self)
    }

    pub fn known_null_result(&self) -> bool {
        super::strings::known_null(&self.input)
    }

    pub fn known_missing_initializer(&self) -> bool {
        self.known_null_result()
            && (matches!(self.input, Expression::Constant(_))
                || self.chars.as_ref().is_some_and(|chars| {
                    !chars.is_constant() && !super::strings::known_null(chars)
                }))
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        if !self.classic && self.known_null_result() {
            return Ok(Value::null());
        }
        if !self.classic && self.group_key {
            if let Expression::Constant(value) = &self.input {
                if !matches!(value.scalar(), Some(Bson::String(_))) {
                    return Err(error(5156302));
                }
            }
        }
        let input = self.input.eval(root, None)?;
        let bound_chars = if self.classic {
            None
        } else {
            self.chars
                .as_ref()
                .map(|chars| chars.eval(root, None))
                .transpose()?
        };
        let Some(input) = input.filter(|value| !value.is_nullish()) else {
            return Ok(Value::null());
        };
        let text = string(&input, if self.classic { 50699 } else { 5156302 })?;
        let characters = if let Some(chars) = &self.chars {
            let value = if self.classic {
                chars.eval(root, None)?
            } else {
                bound_chars.unwrap()
            };
            let Some(value) = value.filter(|value| !value.is_nullish()) else {
                return Ok(Value::null());
            };
            let chars = string(&value, if self.classic { 50700 } else { 5156303 })?;
            if chars.len() > 4096 {
                return Err(error(if self.classic { 12066800 } else { 12066801 }));
            }
            Some(chars.chars().collect::<HashSet<_>>())
        } else {
            None
        };
        let matches = |character: char| {
            characters.as_ref().map_or_else(
                || default_whitespace(character),
                |characters| characters.contains(&character),
            )
        };
        let text = if self.name != "$rtrim" {
            text.trim_start_matches(matches)
        } else {
            text
        };
        let text = if self.name != "$ltrim" {
            text.trim_end_matches(matches)
        } else {
            text
        };
        if self.classic && text.len() >= crate::MAX_BSON_BYTES {
            return Err(error(16493));
        }
        Value::from_bson(Bson::String(text.to_owned()))
    }
}

fn default_whitespace(character: char) -> bool {
    matches!(character as u32, 0 | 9..=13 | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a)
}

fn string(value: &Value, code: i32) -> Result<&str> {
    match value.scalar() {
        Some(Bson::String(text)) => Ok(text),
        _ => Err(error(code)),
    }
}

fn error(code: i32) -> Error {
    let name = match code {
        50694 => "Location50694",
        50695 => "Location50695",
        50696 => "Location50696",
        50699 => "Location50699",
        50700 => "Location50700",
        5156302 => "Location5156302",
        5156303 => "Location5156303",
        12066800 => "Location12066800",
        12066801 => "Location12066801",
        16493 => "Location16493",
        _ => unreachable!("registered trim error"),
    };
    Error::new(code, name, "invalid trim expression argument or result")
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
    fn trim_matches_captured_whitespace_and_bson() {
        for line in include_str!("../tests/fixtures/trim.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let columns: Vec<_> = line.split('\t').collect();
            let root = Value::from_document(decode(columns[0])).unwrap();
            let expression =
                Expression::parse(decode(columns[1]).get("r").unwrap(), &Context::default())
                    .unwrap();
            let result = (|| -> Result<Option<Value>> {
                let mut classic = columns[2] == "aggregate";
                let mut expression = expression.optimize_for_group(&mut classic)?;
                expression.configure_group_execution(classic);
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
