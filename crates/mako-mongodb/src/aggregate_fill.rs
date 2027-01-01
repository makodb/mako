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
    fn parse(operand: &'a Bson, context: &Context) -> Result<Self> {
        if context.api_strict() {
            return Err(Error::new(
                323,
                "APIStrictError",
                "$fill is not allowed with 'apiStrict: true' in API Version 1",
            ));
        }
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

/// Expand the optional stage instructions into explicit window inputs.
/// An empty sort pattern means stream order. The window builder accepts it
/// for carry forward and requires exactly one sort key for interpolation.
pub(super) fn expand(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Vec<Stage>> {
    let Some(spec) = operand.as_document() else {
        return parse(operand, context, allow_disk);
    };
    let Ok(output) = spec.get_document("output") else {
        return parse(operand, context, allow_disk);
    };
    let absent = |value: &Bson| matches!(value, Bson::Null | Bson::Undefined);
    let empty = |value: &Bson| {
        value.as_document().is_some_and(|target| {
            target
                .iter()
                .all(|(key, arg)| key == "method" && absent(arg))
        })
    };
    let stream_order = spec.get("sortBy").is_none_or(absent)
        && output
            .values()
            .filter_map(Bson::as_document)
            .any(|d| d.contains_key("method"));
    if !stream_order && !output.values().any(empty) {
        return parse(operand, context, allow_disk);
    }
    let active: Document = output
        .iter()
        .filter(|(_, target)| !empty(target))
        .map(|(field, target)| (field.clone(), target.clone()))
        .collect();
    if active.is_empty() {
        // A nonempty list of no-ops still validates the stage options.
        Options::parse(operand, context)?.partition(context, false)?;
        return Ok(Vec::new());
    }
    let mut stage = Document::new();
    for (key, value) in spec {
        if key != "output" {
            stage.insert(key, value.clone());
        }
    }
    stage.insert("output", active);
    if stream_order {
        stage.insert("sortBy", Document::new());
    }
    parse(&stage.into(), context, allow_disk)
}

pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Vec<Stage>> {
    let options = Options::parse(operand, context)?;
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
    fn carry_uses_the_input_stream_and_skips_unassigned_targets() -> Result<()> {
        use crate::aggregate::Pipeline;
        let context = Context::default();
        let carry = doc! {"$fill":{"output":{
            "price":{"method":"locf"}, "unknown":{}, "unused":{"method":null}
        }}};
        for ordered in [false, true] {
            let mut stages = Vec::new();
            if ordered {
                stages.push(doc! {"$sort":{"seq":1}}.into());
            }
            stages.push(carry.clone().into());
            let mut pipeline = Pipeline::parse_external(&stages, &context, false)?;
            let mut input = [
                doc! {"seq":8,"price":19},
                doc! {"seq":4},
                doc! {"seq":2,"price":11},
            ]
            .into_iter();
            let (rows, more) = pipeline.page_external(9, || Ok(input.next()))?;
            assert!(!more);
            assert_eq!(rows.len(), 3);
            assert_eq!(
                rows[1],
                doc! {"seq":4,"price": if ordered { 11 } else { 19 }}
            );
        }
        let expand_output = |output| {
            let stage = doc! {"output":output};
            expand(&stage.into(), &context, false)
        };
        assert!(expand_output(doc! {"skip":{}})?.is_empty());
        assert_eq!(expand_output(doc! {}).err().unwrap().code, 6050203);
        assert_eq!(
            expand_output(doc! {"bad":{"other":7}}).err().unwrap().code,
            40415
        );
        let mixed = doc! {"price":{"method":"locf"},"cost":{"method":"linear"}};
        assert_eq!(expand_output(mixed).err().unwrap().code, 605001);
        Ok(())
    }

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
