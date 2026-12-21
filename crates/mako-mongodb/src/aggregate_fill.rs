//! Parse $fill into shared window functions followed by ordinary $addFields.
use super::{
    window::{self, Column},
    Stage,
};
use crate::{
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    expression::{field_path, Context, Expression},
    pipeline_stage::Transform,
};
use bson::{doc, Bson, Document};

#[derive(Default)]
struct Options<'a> {
    partition: Option<&'a Bson>,
    fields: Option<Vec<&'a str>>,
    sort: Option<&'a Document>,
    output: Option<&'a Document>,
}

impl<'a> Options<'a> {
    fn parse(operand: &'a Bson) -> Result<Self> {
        let spec = operand.as_document().ok_or_else(|| {
            Error::new(
                9,
                "FailedToParse",
                format!(
                    "The $fill stage specification must be an object, found {}",
                    bson_type_name(operand)
                ),
            )
        })?;
        let mut options = Self::default();
        for (key, value) in spec {
            match key.as_str() {
                Some("partitionBy") => {
                    if !matches!(value, Bson::Document(_) | Bson::String(_)) {
                        return Err(wrong_types("$fill.partitionBy", value, ""));
                    }
                    options.partition = Some(value);
                }
                Some("sortBy" | "partitionByFields" | "output")
                    if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("sortBy") => {
                    options.sort = Some(
                        value
                            .as_document()
                            .ok_or_else(|| wrong_type("$fill.sortBy", value, "object"))?,
                    )
                }
                Some("partitionByFields") => {
                    let array = value
                        .as_array()
                        .ok_or_else(|| wrong_type("$fill.partitionByFields", value, "array"))?;
                    let mut fields = Vec::new();
                    for (index, field) in array.iter().enumerate() {
                        if !matches!(field, Bson::Null | Bson::Undefined) {
                            fields.push(field.as_str().ok_or_else(|| {
                                wrong_type(
                                    &format!("$fill.partitionByFields.{index}"),
                                    field,
                                    "string",
                                )
                            })?);
                        }
                    }
                    options.fields = Some(fields);
                }
                Some("output") => {
                    options.output = Some(
                        value
                            .as_document()
                            .ok_or_else(|| wrong_type("$fill.output", value, "object"))?,
                    )
                }
                _ => return Err(unknown("$fill", key)),
            }
        }
        Ok(options)
    }

    fn partition(&self, context: &Context, methods: bool) -> Result<Option<Expression>> {
        if self.partition.is_some() && self.fields.is_some() {
            return Err(Error::new(
                6050204,
                "Location6050204",
                "Maximum one of 'partitionBy' and 'partitionByFields can be specified in '$fill'",
            ));
        }
        if let Some(fields) = &self.fields {
            if fields.is_empty() {
                return Ok(None);
            }
            let mut compound = Document::new();
            for path in fields {
                let parts = field_path(path)?;
                let mut parent = &mut compound;
                for part in &parts[..parts.len() - 1] {
                    if !parent.get(part).is_some_and(|v| v.as_document().is_some()) {
                        parent.insert(part, Document::new());
                    }
                    parent = parent.get_document_mut(part).unwrap();
                }
                parent.insert(parts.last().unwrap(), format!("${path}"));
            }
            return Ok(Some(Expression::parse(&Bson::Document(compound), context)?));
        }
        if !methods {
            return Ok(None);
        }
        self.partition
            .map(|spec| Expression::parse(spec, context))
            .transpose()
    }
}

pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Vec<Stage>> {
    if context.api_strict() {
        return Err(Error::new(
            323,
            "APIStrictError",
            "$fill is not allowed with 'apiStrict: true' in API Version 1",
        ));
    }
    let options = Options::parse(operand)?;
    let output = options.output.ok_or_else(|| missing("$fill.output"))?;
    if output.is_empty() {
        return Err(Error::new(
            6050203,
            "Location6050203",
            "The output field in '$fill' must contain an object with at least one element",
        ));
    }
    let mut assignments = Document::new();
    let mut columns = Vec::new();
    for (field, spec) in output {
        let spec = spec.as_document().ok_or_else(|| {
            Error::new(
                6050200,
                "Location6050200",
                "Each fill output specification must be an object with exactly one field",
            )
        })?;
        let mut method = None;
        for (key, value) in spec {
            match key.as_str() {
                Some("value") => {}
                Some("method") if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("method") => {
                    method = Some(
                        value
                            .as_str()
                            .ok_or_else(|| wrong_type("$fill.method", value, "string"))?,
                    )
                }
                _ => return Err(unknown("$fill", key)),
            }
        }
        if let Some(value) = spec.get("value") {
            if method.is_some() {
                return Err(Error::new(6050201,"Location6050201","Each fill output specification must have exactly one of 'method' or 'value' fields, not both"));
            }
            assignments.insert(
                field.clone(),
                doc! {"$ifNull": [format!("${field}"),value.clone()]},
            );
        } else if let Some(method) = method {
            if !matches!(method, "locf" | "linear") {
                return Err(Error::new(
                    6050202,
                    "Location6050202",
                    "Method must be either locf or linear",
                ));
            }
            let input = Expression::parse(&Bson::String(format!("${field}")), context)?;
            columns.push(Column::fill(field_path(field)?, input, method == "linear"));
        } else {
            return Err(Error::new(
                6050200,
                "Location6050200",
                "Each fill output specification must have a method or value",
            ));
        }
    }
    let partition = options.partition(context, !columns.is_empty())?;
    let mut stages = Vec::new();
    if !columns.is_empty() {
        if options.sort.is_none() {
            return Err(missing("$fill.sortBy"));
        }
        stages.extend(window::build(partition, options.sort, columns, allow_disk)?);
    }
    if !assignments.is_empty() {
        let transform =
            Transform::parse(&"$addFields".into(), &Bson::Document(assignments), context)?.unwrap();
        stages.push(Stage::Transform(Box::new(transform)));
    }
    Ok(stages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_methods_require_order_and_value_replacement_does_not() {
        let request = |options| parse(&Bson::Document(options), &Context::default(), false);
        for method in ["linear", "locf"] {
            let mut spec = doc! {"output": {"v": {"method": method}}};
            assert!(request(spec.clone()).is_err());
            spec.insert("sortBy", doc! {"x": 1});
            assert!(request(spec).is_ok());
        }
        assert!(request(doc! {"output": {"v": {}}}).is_err());
        assert!(request(doc! {"output": {"v": {"value": 0}}}).is_ok());
    }
}
