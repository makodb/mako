//! Transform stages share parsing and execution over intermediate values.
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    projection::Projection,
};
use bson::Bson;

pub(crate) enum Transform {
    Project(Projection),
    Replace(Expression),
}

impl Transform {
    pub fn parse(name: &str, operand: &Bson, context: &Context) -> Result<Option<Self>> {
        Ok(Some(match name {
            "$set" | "$addFields" | "$project" => {
                let document = operand.as_document().ok_or_else(|| {
                    if name == "$project" {
                        Error::new(15969, "Location15969", "$project needs an object")
                    } else {
                        Error::new(40272, "Location40272", "added fields must be an object")
                    }
                })?;
                Self::Project(Projection::parse_pipeline(
                    document,
                    name != "$project",
                    context,
                )?)
            }
            "$unset" => {
                let paths = match operand {
                    Bson::String(path) => vec![path.as_str()],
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
                                value.as_str().ok_or_else(|| {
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
            "$replaceWith" => Self::Replace(Expression::parse(operand, context)?),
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
                Self::Replace(Expression::parse(expression, context)?)
            }
            _ => return Ok(None),
        }))
    }

    pub fn apply(&self, input: &Value) -> Result<Value> {
        match self {
            Self::Project(projection) => projection.apply_pipeline(input),
            Self::Replace(expression) => expression
                .evaluate(input, None)?
                .filter(|value| value.fields().is_some())
                .ok_or_else(|| {
                    Error::new(
                        40228,
                        "Location40228",
                        "replacement root must evaluate to an object",
                    )
                }),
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
                "pipeline stage must contain exactly one field",
            ));
        }
        let name = stage.keys().next().unwrap();
        if !crate::aggregation_names::stage(name) {
            return Err(Error::new(
                40324,
                "Location40324",
                format!("unrecognized pipeline stage {name}"),
            ));
        }
    }
    Ok(())
}
