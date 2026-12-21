//! Literal field names and ordered object mutation, including deferred children.
use super::Scope;
use super::{Context, Expression};
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    pub field: Box<Expression>,
    pub input: Box<Expression>,
    pub value: Option<Box<Expression>>,
    name: Option<bson::FieldName>,
}

impl Function {
    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let get = operator == "$getField";
        let unset = operator == "$unsetField";
        let mut field = None;
        let mut input = None;
        let mut value = None;
        let mut field_reference = false;
        match operand {
            Bson::Document(document)
                if !(get && document.keys().next().is_some_and(|n| n.starts_with('$'))) =>
            {
                for (name, operand) in document {
                    match name.as_str() {
                        Some("field") => {
                            field = Some(Expression::parse(operand, context)?);
                            field_reference = operand
                                .as_string_bytes()
                                .is_some_and(|v| v.starts_with(b"$"));
                        }
                        Some("input") => input = Some(Expression::parse(operand, context)?),
                        Some("value") if !get && !unset => {
                            value = Some(Expression::parse(operand, context)?)
                        }
                        _ => {
                            return Err(error(
                                if get { 3041701 } else { 4161101 },
                                "unknown field-expression argument",
                            ))
                        }
                    }
                }
            }
            _ if get => {
                field = Some(Expression::parse(operand, context)?);
                input = Some(context.parse_reference("$$CURRENT")?);
            }
            _ => return Err(error(4161100, "field mutation requires an object argument")),
        }
        let field =
            field.ok_or_else(|| error(if get { 3041702 } else { 4161102 }, "field is required"))?;
        if unset {
            value = Some(Expression::Remove);
        }
        if !get && value.is_none() {
            return Err(error(4161103, "value is required"));
        }
        let input =
            input.ok_or_else(|| error(if get { 3041703 } else { 4161109 }, "input is required"))?;
        let name = if get {
            None
        } else {
            if field_reference {
                return Err(error(
                    4161108,
                    "field path references are not allowed as field names",
                ));
            }
            let Expression::Constant(value) = &field else {
                return Err(error(4161106, "field must be a constant string expression"));
            };
            let Some(name) = value.scalar().and_then(Bson::as_string_bytes) else {
                return Err(error(4161107, "field must be a string"));
            };
            if name.contains(&0) {
                return Err(error(9534700, "field cannot contain a null byte"));
            }
            Some(bson::FieldName::from(name))
        };
        Ok(Self {
            field: Box::new(field),
            input: Box::new(input),
            value: value.map(Box::new),
            name,
        })
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Option<Value>> {
        if let Some(name) = &self.name {
            let Some(input) = self.input.eval(root, None)?.filter(|v| !v.is_nullish()) else {
                return Ok(Some(Value::null()));
            };
            if input.fields().is_none() {
                return Err(error(4161105, "field mutation input must be an object"));
            }
            let value = self.value.as_ref().unwrap().eval(root, None)?;
            return Ok(Some(input.with_literal_field(name, value)));
        }
        let field = self.field.eval(root, None)?;
        let Some(name) = field
            .as_ref()
            .and_then(Value::scalar)
            .and_then(Bson::as_string_bytes)
        else {
            return Err(error(3041704, "field must evaluate to a string"));
        };
        // A missing input yields null. Only a missing key in an existing
        // object yields a missing result and omits a projected field.
        let Some(input) = self.input.eval(root, None)?.filter(|v| !v.is_nullish()) else {
            return Ok(Some(Value::null()));
        };
        if input.fields().is_none() {
            return Err(Error::new(
                14,
                "TypeMismatch",
                "$getField input must be an object",
            ));
        }
        // Reads of constant BSON objects also populate their classic cache.
        input.enable_cursor_cache();
        input.cache_field(name);
        Ok(input.get(name).cloned())
    }
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        3041701 => "Location3041701",
        3041702 => "Location3041702",
        3041703 => "Location3041703",
        3041704 => "Location3041704",
        4161100 => "Location4161100",
        4161101 => "Location4161101",
        4161102 => "Location4161102",
        4161103 => "Location4161103",
        4161105 => "Location4161105",
        4161106 => "Location4161106",
        4161107 => "Location4161107",
        4161108 => "Location4161108",
        4161109 => "Location4161109",
        9534700 => "Location9534700",
        _ => unreachable!(),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_field_distinguishes_absent_input_absent_key_and_wrong_type() {
        use bson::doc;

        let expression = Expression::parse(
            &Bson::Document(doc! {"$getField":{"field":"k","input":"$object"}}),
            &Context::default(),
        )
        .unwrap();
        let read = |doc| expression.evaluate(&Value::from_document(doc)?, None);
        for doc in [
            doc! {},
            doc! {"object":null},
            doc! {"object":Bson::Undefined},
            doc! {"object":{"k":null}},
        ] {
            assert_eq!(read(doc).unwrap().unwrap().scalar(), Some(&Bson::Null));
        }
        assert!(read(doc! {"object":{}}).unwrap().is_none());
        assert_eq!(
            read(doc! {"object":{"k":1}}).unwrap().unwrap().scalar(),
            Some(&Bson::Int32(1))
        );
        for doc in [
            doc! {"object":true},
            doc! {"object":"text"},
            doc! {"object":[{"k":1}]},
        ] {
            assert!(read(doc).is_err());
        }
    }

    #[test]
    fn field_reads_preserve_snapshots_and_mutations_reset_them() {
        for line in include_str!("../tests/fixtures/field_expression_snapshots.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let root = Value::from_document(decode(parts[0])).unwrap();
            root.enable_cursor_cache();
            let expression =
                Expression::parse(decode(parts[1]).get("v").unwrap(), &Context::default())
                    .unwrap()
                    .optimize()
                    .unwrap();
            let value = expression.evaluate(&root, None).unwrap().unwrap();
            let expected = parts[2].parse::<usize>().unwrap();
            let restored = crate::expression_value::storage::decode(
                &crate::expression_value::storage::serialize(&value).unwrap(),
            )
            .unwrap();
            assert_eq!(value.expression_memory(true), expected, "{line}");
            assert_eq!(restored.expression_memory(true), expected, "{line}");
        }
    }
    fn decode(text: &str) -> bson::Document {
        let bytes = text
            .as_bytes()
            .chunks_exact(2)
            .map(|v| u8::from_str_radix(std::str::from_utf8(v).unwrap(), 16).unwrap())
            .collect::<Vec<_>>();
        crate::codec::decode(&bytes).unwrap()
    }
    #[test]
    fn field_mutation_layout_values_and_storage_match_reference() {
        for line in crate::test_fixture("field_expression_memory.tsv")
            .lines()
            .filter(|l| !l.starts_with('#'))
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
                "{line}"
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
                assert_eq!(output.expression_memory(true), expected, "{line}");
            }
        }
    }
}
