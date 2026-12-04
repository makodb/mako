//! Zip preserves logical array slots, including missing defaults, until BSON output.
use super::{Context, Expression, Scope};
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;

#[derive(Clone)]
pub(crate) struct Function {
    pub inputs: Vec<Expression>,
    pub defaults: Vec<Expression>,
    pub(super) longest: bool,
}

impl Function {
    pub fn parse(operand: &Bson, context: &Context) -> Result<Self> {
        let fields = operand
            .as_document()
            .ok_or_else(|| error(34460, "$zip requires an object"))?;
        let mut function = Self {
            inputs: Vec::new(),
            defaults: Vec::new(),
            longest: false,
        };
        for (name, value) in fields {
            match name.as_str() {
                Some("inputs") | Some("defaults") => {
                    let inputs = name == "inputs";
                    let values = value.as_array().ok_or_else(|| {
                        error(
                            if inputs { 34461 } else { 34462 },
                            "$zip argument must be an array",
                        )
                    })?;
                    let output = if inputs {
                        &mut function.inputs
                    } else {
                        &mut function.defaults
                    };
                    for value in values {
                        output.push(Expression::parse(value, context)?);
                    }
                }
                Some("useLongestLength") => {
                    function.longest = value
                        .as_bool()
                        .ok_or_else(|| error(34463, "$zip useLongestLength must be boolean"))?
                }
                _ => return Err(error(34464, "unknown $zip argument")),
            }
        }
        if function.inputs.is_empty() {
            return Err(error(34465, "$zip requires at least one input"));
        }
        if !function.longest && !function.defaults.is_empty() {
            return Err(error(34466, "$zip defaults require useLongestLength"));
        }
        if !function.defaults.is_empty() && function.defaults.len() != function.inputs.len() {
            return Err(error(34467, "$zip defaults must match input count"));
        }
        Ok(function)
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.inputs = self
            .inputs
            .into_iter()
            .map(|v| v.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        self.defaults = self
            .defaults
            .into_iter()
            .map(|v| v.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        Ok(self)
    }

    pub fn evaluate(&self, scope: &Scope<'_>) -> Result<Option<Value>> {
        let mut inputs = Vec::new();
        let (mut minimum, mut maximum) = (usize::MAX, 0);
        for expression in &self.inputs {
            let Some(value) = expression.eval(scope, None)?.filter(|v| !v.is_nullish()) else {
                return Ok(Some(Value::null()));
            };
            let Data::Array(values) = value.data() else {
                return Err(error(34468, "$zip input must be an array"));
            };
            minimum = minimum.min(values.len());
            maximum = maximum.max(values.len());
            inputs.push(value);
        }
        let mut defaults = Vec::new();
        if minimum != maximum {
            for expression in &self.defaults {
                defaults.push(expression.eval(scope, None)?.unwrap_or_else(Value::missing));
            }
        }
        let length = if self.longest { maximum } else { minimum };
        let mut output = Vec::new();
        let mut bytes = 0usize;
        for row in 0..length {
            let mut values = Vec::new();
            for (column, input) in inputs.iter().enumerate() {
                let Data::Array(input) = input.data() else {
                    unreachable!()
                };
                values.push(
                    input
                        .get(row)
                        .cloned()
                        .or_else(|| defaults.get(column).cloned())
                        .unwrap_or_else(Value::null),
                );
            }
            let row = Value::array(values);
            bytes = bytes.saturating_add(row.expression_memory(true));
            if bytes > i32::MAX as usize {
                return Err(error(146, "$zip exceeds its memory limit"));
            }
            output.push(row);
        }
        Ok(Some(Value::array(output)))
    }
}

fn error(code: i32, message: &str) -> Error {
    let name = match code {
        146 => "ExceededMemoryLimit",
        34460 => "Location34460",
        34461 => "Location34461",
        34462 => "Location34462",
        34463 => "Location34463",
        34464 => "Location34464",
        34465 => "Location34465",
        34466 => "Location34466",
        34467 => "Location34467",
        34468 => "Location34468",
        _ => unreachable!(),
    };
    Error::new(code, name, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_plans_cache_nested_constant_fields_before_expression_allocation() {
        for (index, line) in include_str!("../tests/fixtures/zip_index_constant_memory.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let mut expression =
                Expression::parse(decode(parts[0]).get("v").unwrap(), &Context::default())
                    .unwrap()
                    .optimize()
                    .unwrap();
            expression.reparse_constants();
            if parts[1] == "1" {
                expression.cache_constant_fields();
            }
            let value = expression
                .evaluate(&Value::object(Vec::new()), None)
                .unwrap()
                .unwrap();
            for value in [
                value.clone(),
                value.owned(),
                crate::expression_value::storage::decode(
                    &crate::expression_value::storage::serialize(&value).unwrap(),
                )
                .unwrap(),
            ] {
                assert_eq!(
                    value.expression_memory(true),
                    parts[2].parse::<usize>().unwrap(),
                    "row {index}"
                );
            }
        }
    }

    #[test]
    fn constant_allocation_matches_pipeline_and_query_execution_modes() {
        for (index, line) in include_str!("../tests/fixtures/zip_memory_modes.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let mode = parts[0];
            let root = Value::from_document(bson::doc! {"_id": 0, "v": []}).unwrap();
            root.enable_cursor_cache();
            let expression =
                Expression::parse(decode(parts[1]).get("v").unwrap(), &Context::default()).unwrap();
            let mut classic = true;
            let mut expression = if mode == "group" {
                classic = false;
                expression.optimize_for_group(&mut classic).unwrap()
            } else {
                expression.optimize().unwrap()
            };
            let mut dependencies = super::super::Dependencies::default();
            expression.dependencies(&mut dependencies);
            let dependent = dependencies.whole || !dependencies.paths.is_empty();
            if matches!(mode, "query" | "match" | "count" | "update" | "delete")
                || mode == "aggregate" && dependent
                || mode == "blocked_match" && !dependent
            {
                expression.reparse_constants();
            }
            if mode == "group" {
                expression.configure_group_execution(classic);
            }
            let value = expression.evaluate(&root, None).unwrap().unwrap();
            assert_eq!(
                value.expression_memory(classic),
                parts[2].parse::<usize>().unwrap(),
                "row {index}, {mode}"
            );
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
    fn zip_slots_and_storage_match_reference_memory() {
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/zip_expression_memory.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let parts = line.split('\t').collect::<Vec<_>>();
            let root = Value::from_document(decode(parts[0])).unwrap();
            root.enable_cursor_cache();
            let mut expression =
                Expression::parse(decode(parts[1]).get("v").unwrap(), &Context::default())
                    .unwrap()
                    .optimize()
                    .unwrap();
            // A field-dependent projection is absorbed into the collection
            // query. Literal-only projections stay in the pipeline here.
            if parts[4] == "1" {
                expression.reparse_constants();
            }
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
