//! Object/array conversion keeps field order and executor-specific validation.
use super::Scope;
use super::{Context, Expression};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::collections::HashMap;

#[derive(Clone)]
pub(crate) struct Function {
    pub operand: Box<Expression>,
    pub classic: bool,
    to_array: bool,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        if self.to_array {
            "$objectToArray"
        } else {
            "$arrayToObject"
        }
    }

    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let operands = match operand {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        }
        .iter()
        .map(|value| Expression::parse(value, context))
        .collect::<Result<Vec<_>>>()?;
        let [operand]: [Expression; 1] = operands
            .try_into()
            .map_err(|_| error(16020, "object conversion requires one argument"))?;
        Ok(Self {
            operand: Box::new(operand),
            classic: true,
            to_array: operator == "$objectToArray",
        })
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operand = Box::new(self.operand.optimize_tracking(classic)?);
        Ok(self)
    }

    pub fn known_missing_initializer(&self) -> bool {
        // Numeric null folding removes the newer executor's conversion input.
        // A nested container conversion still has a runtime null branch, so
        // this distinction must not propagate through arbitrary expressions.
        match self.operand.as_ref() {
            Expression::Constant(value) => value.is_nullish(),
            Expression::Math(function) => function.known_missing_initializer(),
            Expression::BinaryMath(function) => function.known_missing_initializer(),
            Expression::Rounding(function) => function.known_missing_initializer(),
            _ => false,
        }
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let Some(input) = self
            .operand
            .eval(root, None)?
            .filter(|value| !value.is_nullish())
        else {
            return Ok(Value::null());
        };
        if self.to_array {
            self.object_to_array(&input)
        } else {
            self.array_to_object(&input)
        }
    }

    fn object_to_array(&self, input: &Value) -> Result<Value> {
        let Data::Object { fields, .. } = input.data() else {
            return Err(error(
                if self.classic { 40390 } else { 5153215 },
                "$objectToArray requires an object",
            ));
        };
        let mut output = Vec::with_capacity(fields.len());
        for (name, value) in fields {
            if self.classic {
                input.cache_field(name);
            }
            // Copying a BSON-backed value retains its BSON representation in
            // the newer executor; only the new pair and outer array are native.
            output.push(Value::object(vec![
                ("k".into(), Value::from_bson(Bson::from(name.clone()))?),
                ("v".into(), value.clone()),
            ]));
        }
        Ok(Value::array(output))
    }

    fn array_to_object(&self, input: &Value) -> Result<Value> {
        let Data::Array(values) = input.data() else {
            return Err(error(
                if self.classic { 40386 } else { 5153200 },
                "$arrayToObject requires an array",
            ));
        };
        let Some(first) = values.first() else {
            // The classic empty result owns the reference's empty BSON object
            // (133 bytes), rather than an unallocated computed object (24).
            return if self.classic {
                Value::from_bson(Bson::Document(bson::Document::new()))
            } else {
                Ok(Value::object(Vec::new()))
            };
        };
        let array_format = match first.data() {
            Data::Array(_) => true,
            Data::Object { .. } => false,
            _ => {
                return Err(error(
                    if self.classic { 40398 } else { 5153201 },
                    "invalid pair format",
                ))
            }
        };
        let mut positions = HashMap::new();
        let mut fields: Vec<(bson::FieldName, Value)> = Vec::new();
        for value in values {
            let (key, value) = if array_format {
                self.array_pair(value)?
            } else {
                self.object_pair(value)?
            };
            // Replacing a duplicate key retains its original field position.
            if let Some(index) = positions.get(key).copied() {
                fields[index] = (bson::FieldName::from(key), value.clone());
            } else {
                positions.insert(key.to_owned(), fields.len());
                fields.push((bson::FieldName::from(key), value.clone()));
            }
        }
        Ok(Value::object(fields))
    }

    fn array_pair<'a>(&self, input: &'a Value) -> Result<(&'a [u8], &'a Value)> {
        let Data::Array(values) = input.data() else {
            return Err(error(
                if self.classic { 40396 } else { 5153202 },
                "inconsistent pair format",
            ));
        };
        if self.classic {
            if values.len() != 2 {
                return Err(error(40397, "array pair must have two elements"));
            }
            let key = string(&values[0], 40395)?;
            check_key(key, 4940400)?;
            return Ok((key, &values[1]));
        }
        let first = values
            .first()
            .ok_or_else(|| error(5153203, "array pair is empty"))?;
        let key = string(first, 5153204)?;
        let value = values
            .get(1)
            .ok_or_else(|| error(5153205, "array pair has no value"))?;
        if values.len() != 2 {
            return Err(error(5153206, "array pair has extra elements"));
        }
        check_key(key, 5153207)?;
        Ok((key, value))
    }

    fn object_pair<'a>(&self, input: &'a Value) -> Result<(&'a [u8], &'a Value)> {
        let Data::Object { fields, .. } = input.data() else {
            return Err(error(
                if self.classic { 40391 } else { 5153208 },
                "inconsistent pair format",
            ));
        };
        if self.classic {
            if fields.len() != 2 {
                return Err(error(40392, "object pair must have two fields"));
            }
            input.cache_field("k");
            input.cache_field("v");
            let key = input.get("k");
            let value = input.get("v");
            let (Some(key), Some(value)) = (key, value) else {
                return Err(error(40393, "object pair needs k and v fields"));
            };
            let key = string(key, 40394)?;
            check_key(key, 4940401)?;
            return Ok((key, value));
        }
        match fields.len() {
            0 => return Err(error(5153209, "object pair is empty")),
            1 => return Err(error(5153210, "object pair has only one field")),
            2 => (),
            _ => return Err(error(5153211, "object pair has extra fields")),
        }
        // The pinned 8.0.38 builtin rejects the reverse v/k order, despite its
        // unreachable swap branch. Constant folding still uses classic rules.
        if fields[0].0 != "k" || fields[1].0 != "v" {
            return Err(error(5153212, "object pair needs k then v fields"));
        }
        let key = string(&fields[0].1, 5153213)?;
        check_key(key, 5153214)?;
        Ok((key, &fields[1].1))
    }
}

fn string(value: &Value, code: i32) -> Result<&[u8]> {
    match value.scalar().and_then(Bson::as_string_bytes) {
        Some(value) => Ok(value),
        _ => Err(error(code, "object key must be a string")),
    }
}

fn check_key(key: &[u8], code: i32) -> Result<()> {
    if key.contains(&0) {
        return Err(error(code, "object key contains a null byte"));
    }
    Ok(())
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        16020 => "Location16020",
        40386 => "Location40386",
        40390 => "Location40390",
        40391 => "Location40391",
        40392 => "Location40392",
        40393 => "Location40393",
        40394 => "Location40394",
        40395 => "Location40395",
        40396 => "Location40396",
        40397 => "Location40397",
        40398 => "Location40398",
        4940400 => "Location4940400",
        4940401 => "Location4940401",
        5153200 => "Location5153200",
        5153201 => "Location5153201",
        5153202 => "Location5153202",
        5153203 => "Location5153203",
        5153204 => "Location5153204",
        5153205 => "Location5153205",
        5153206 => "Location5153206",
        5153207 => "Location5153207",
        5153208 => "Location5153208",
        5153209 => "Location5153209",
        5153210 => "Location5153210",
        5153211 => "Location5153211",
        5153212 => "Location5153212",
        5153213 => "Location5153213",
        5153214 => "Location5153214",
        5153215 => "Location5153215",
        _ => unreachable!("registered object conversion error"),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_allocation_and_storage_match_captured_reference() {
        for line in include_str!("../tests/fixtures/object_conversion_memory.tsv").lines() {
            if line.starts_with('#') {
                continue;
            }
            let columns: Vec<_> = line.split('\t').collect();
            let bytes = columns[2]
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let document = crate::codec::decode(&bytes).unwrap();
            for classic in [true, false] {
                let root = Value::from_document(document.clone()).unwrap();
                root.enable_cursor_cache();
                let operand = if columns[1] == "field" {
                    Bson::String("$v".into())
                } else {
                    Bson::Document(
                        bson::doc! {"$cond": ["$flag", {"$literal": document.get("v").unwrap()}, "$v"]},
                    )
                };
                let mut expression = Expression::parse(
                    &Bson::Document(
                        [(columns[0].to_owned(), Bson::Array(vec![operand]))]
                            .into_iter()
                            .collect(),
                    ),
                    &Context::default(),
                )
                .unwrap()
                .optimize()
                .unwrap();
                expression.configure_group_execution(classic);
                let value = expression.evaluate(&root, None).unwrap().unwrap();
                let restored = crate::expression_value::storage::decode(
                    &crate::expression_value::storage::serialize(&value).unwrap(),
                )
                .unwrap();
                let expected = columns[if classic { 3 } else { 4 }]
                    .parse::<usize>()
                    .unwrap();
                for output in [value.clone(), value.owned(), restored] {
                    assert_eq!(output.expression_memory(classic), expected, "{line}");
                }
            }
        }
    }
}
