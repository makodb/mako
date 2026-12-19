//! Transform stages share parsing and execution over intermediate values.
use crate::{
    error::{Error, Result},
    expression::{Context, Dependencies, Expression},
    expression_value::Value,
    projection::Projection,
};
use bson::Bson;

#[derive(Clone)]
pub(crate) enum Transform {
    Project(Projection),
    Replace {
        expression: Expression,
        label: &'static str,
    },
    DocumentsArray(Expression),
    DocumentsRoot,
}

impl Transform {
    pub fn dependencies(&mut self, dependencies: &mut Dependencies) -> bool {
        match self {
            Self::DocumentsRoot => {
                dependencies.whole = true;
                true
            }
            Self::Project(projection) => projection.dependencies(dependencies),
            Self::Replace { expression, .. } | Self::DocumentsArray(expression) => {
                expression.dependencies(dependencies);
                true
            }
        }
    }

    pub fn inclusion_projection(&self) -> bool {
        matches!(self, Self::Project(projection) if projection.inclusion())
    }

    pub fn parsed_classic_group(&self) -> bool {
        match self {
            Self::DocumentsRoot | Self::DocumentsArray(_) => true,
            Self::Project(projection) => projection.parsed_classic_group(),
            Self::Replace { expression, .. } => expression.parsed_classic_group(),
        }
    }

    pub fn optimize(&mut self) -> Result<()> {
        match self {
            Self::DocumentsRoot => Ok(()),
            Self::Project(projection) => projection.optimize(),
            Self::Replace { expression, .. } | Self::DocumentsArray(expression) => {
                *expression = std::mem::replace(expression, Expression::Remove).optimize()?;
                Ok(())
            }
        }
    }

    pub fn source_projection(&self, expressions: bool) -> bool {
        matches!(self, Self::Project(projection) if projection.source_projection(expressions))
    }

    pub fn renames_fields(&self) -> bool {
        matches!(self, Self::Project(projection) if projection.renames_fields())
    }

    pub fn input_path(&self, path: &[bson::FieldName]) -> Option<Vec<bson::FieldName>> {
        match self {
            Self::Project(projection) => projection.input_path(path),
            Self::Replace { .. } | Self::DocumentsRoot | Self::DocumentsArray(_) => None,
        }
    }

    pub fn permits_match_movement(&self) -> bool {
        matches!(self, Self::Project(_))
    }

    pub fn parse(
        name: &bson::FieldName,
        operand: &Bson,
        context: &Context,
    ) -> Result<Option<Self>> {
        let Some(name) = name.as_str() else {
            return Ok(None);
        };
        Ok(Some(match name {
            "$set" | "$addFields" | "$project" => {
                let document = operand.as_document().ok_or_else(|| {
                    if name == "$project" {
                        Error::new(
                            15969,
                            "Location15969",
                            "$project specification must be an object",
                        )
                    } else {
                        Error::new(
                            40272,
                            "Location40272",
                            format!(
                                "{name} specification stage must be an object, got {}",
                                crate::command::bson_type_name(operand)
                            ),
                        )
                    }
                })?;
                Self::Project(
                    Projection::parse_pipeline(document, name != "$project", context).map_err(
                        |error| {
                            if error.code == 40218 {
                                error
                            } else {
                                error.with_context(&format!("Invalid {name}"))
                            }
                        },
                    )?,
                )
            }
            "$unset" => {
                let paths = match operand {
                    value if value.as_string_bytes().is_some() => {
                        vec![value.as_string_bytes().unwrap()]
                    }
                    Bson::Array(paths) => {
                        if paths.is_empty() {
                            return Err(Error::new(
                                31119,
                                "Location31119",
                                "$unset needs at least one field",
                            ));
                        }
                        paths
                            .iter()
                            .map(|value| {
                                value.as_string_bytes().ok_or_else(|| {
                                    Error::new(
                                        31120,
                                        "Location31120",
                                        "$unset field must be a string",
                                    )
                                })
                            })
                            .collect::<Result<Vec<_>>>()?
                    }
                    _ => {
                        return Err(Error::new(
                            31002,
                            "Location31002",
                            "$unset needs a string or array",
                        ))
                    }
                };
                Self::Project(Projection::parse_unset(&paths)?)
            }
            "$replaceWith" => Self::Replace {
                expression: Expression::parse(operand, context)?,
                label: "'replacement document'",
            },
            "$replaceRoot" => {
                let spec = operand.as_document().ok_or_else(|| {
                    Error::new(40229, "Location40229", "$replaceRoot needs an object")
                })?;
                if spec.keys().any(|name| name != "newRoot") {
                    return Err(Error::new(
                        40415,
                        "IDLUnknownField",
                        "unknown $replaceRoot option",
                    ));
                }
                let expression = spec.get("newRoot").ok_or_else(|| {
                    Error::new(40414, "IDLFailedToParse", "$replaceRoot requires newRoot")
                })?;
                Self::Replace {
                    expression: Expression::parse(expression, context)?,
                    label: "'newRoot' expression",
                }
            }
            _ => return Ok(None),
        }))
    }

    pub fn apply(&self, input: &Value) -> Result<Value> {
        match self {
            Self::Project(projection) => projection.apply_pipeline(input),
            Self::DocumentsArray(expression) => {
                let value = expression.evaluate(input, None)?;
                if !value.as_ref().is_some_and(|value| {
                    matches!(value.data(), crate::expression_value::Data::Array(_))
                }) {
                    return Err(Error::new(
                        5858203,
                        "Location5858203",
                        "an array is expected",
                    ));
                }
                Ok(Value::object(vec![(
                    "_tempDocumentsField".into(),
                    value.unwrap(),
                )]))
            }
            Self::DocumentsRoot => {
                let value = input
                    .get("_tempDocumentsField")
                    .expect("documents source field");
                if value.fields().is_some() {
                    return Ok(value.clone());
                }
                let mut message = b"elements within the array passed to $documents must evaluate to an object, but resulting value was: ".to_vec();
                crate::bson_diagnostic::shared(&mut message, value, true)?;
                message.extend_from_slice(b". Type of resulting value: '");
                let kind = match value.data() {
                    crate::expression_value::Data::Array(_) => "array",
                    crate::expression_value::Data::Scalar(value) => {
                        crate::command::bson_type_name(value)
                    }
                    crate::expression_value::Data::Missing => "missing",
                    crate::expression_value::Data::Object { .. } => unreachable!(),
                };
                message.extend_from_slice(kind.as_bytes());
                message.extend_from_slice(b"'. Input document: ");
                crate::bson_diagnostic::shared(&mut message, input, true)?;
                Err(Error::from_bytes(40228, "Location40228", message))
            }
            Self::Replace { expression, label } => {
                let value = expression
                    .evaluate(input, None)?
                    .unwrap_or_else(Value::missing);
                if value.fields().is_some() {
                    return Ok(value);
                }
                let mut message =
                    format!("{label}  must evaluate to an object, but resulting value was: ")
                        .into_bytes();
                crate::bson_diagnostic::shared(&mut message, &value, true)?;
                message.extend_from_slice(b". Type of resulting value: '");
                let kind = match value.data() {
                    crate::expression_value::Data::Array(_) => "array",
                    crate::expression_value::Data::Scalar(value) => {
                        crate::command::bson_type_name(value)
                    }
                    crate::expression_value::Data::Missing => "missing",
                    crate::expression_value::Data::Object { .. } => unreachable!(),
                };
                message.extend_from_slice(kind.as_bytes());
                message.extend_from_slice(b"'. Input document: ");
                crate::bson_diagnostic::shared(&mut message, input, true)?;
                Err(Error::from_bytes(40228, "Location40228", message))
            }
        }
    }
}

pub(crate) fn validate_envelope(values: &[Bson]) -> Result<()> {
    for value in values {
        let stage = value
            .as_document()
            .ok_or_else(|| Error::new(14, "TypeMismatch", "pipeline stage must be an object"))?;
        if stage.len() != 1 {
            return Err(Error::new(
                40323,
                "Location40323",
                "A pipeline stage specification object must contain exactly one field.",
            ));
        }
        let (name, operand) = stage.iter().next().unwrap();
        if !name.as_str().is_some_and(crate::aggregation_names::stage) {
            return Err(Error::new(
                40324,
                "Location40324",
                format!("Unrecognized pipeline stage name: '{name}'"),
            ));
        }
        crate::query_source::preliminary(name.as_str().unwrap(), operand)?;
        crate::deployment_stage::preliminary(name.as_str().unwrap(), operand)?;
    }
    Ok(())
}
