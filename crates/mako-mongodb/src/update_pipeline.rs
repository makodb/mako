//! Update pipelines execute against an in-memory snapshot and publish only the
//! final document through the existing per-document storage transaction.
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    projection::Projection,
};
use bson::{Bson, Document};

pub(crate) struct Pipeline {
    stages: Vec<Stage>,
}

enum Stage {
    Project(Projection),
    Replace(Expression),
    Forbidden,
}

impl Pipeline {
    /// Stage shape and name errors are parsed per statement. The command
    /// reports them after honoring the batch's ordered execution flag.
    pub fn validate_envelope(values: &[Bson]) -> Result<()> {
        for value in values {
            let stage = value.as_document().ok_or_else(|| {
                Error::new(14, "TypeMismatch", "pipeline stage must be an object")
            })?;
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

    pub fn parse(values: &[Bson], context: &Context) -> Result<Self> {
        Self::validate_envelope(values)?;
        if values.len() > 1000 {
            return Err(Error::new(
                7749501,
                "Location7749501",
                "pipeline exceeds the 1000 stage limit",
            ));
        }
        let mut stages = Vec::new();
        for value in values {
            let (name, operand) = value.as_document().unwrap().iter().next().unwrap();
            stages.push(match name.as_str() {
                "$set" | "$addFields" | "$project" => {
                    let document = operand.as_document().ok_or_else(|| {
                        if name == "$project" {
                            Error::new(15969, "Location15969", "$project needs an object")
                        } else {
                            Error::new(40272, "Location40272", "added fields must be an object")
                        }
                    })?;
                    Stage::Project(Projection::parse_pipeline(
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
                    Stage::Project(Projection::parse_unset(&paths)?)
                }
                "$replaceWith" => Stage::Replace(Expression::parse(operand, context)?),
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
                    Stage::Replace(Expression::parse(expression, context)?)
                }
                "$match" => {
                    let query = operand.as_document().ok_or_else(|| {
                        Error::new(15959, "Location15959", "$match needs an object")
                    })?;
                    crate::query::Query::validate_unoptimized(query, context)?;
                    Stage::Forbidden
                }
                "$sort" => {
                    let spec = operand.as_document().ok_or_else(|| {
                        Error::new(15973, "Location15973", "$sort needs an object")
                    })?;
                    if spec.is_empty() {
                        return Err(Error::new(
                            15976,
                            "Location15976",
                            "$sort needs at least one field",
                        ));
                    }
                    crate::sort::Sort::parse(spec)?;
                    Stage::Forbidden
                }
                _ => {
                    return Err(Error::unsupported(format!(
                        "validation for pipeline stage {name} is not implemented"
                    )))
                }
            });
        }
        if stages.iter().any(|stage| matches!(stage, Stage::Forbidden)) {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "stage is not allowed in an update pipeline",
            ));
        }
        Ok(Self { stages })
    }

    pub fn apply(&self, old: &Document) -> Result<Document> {
        let mut value = Value::from_document(old.clone())?;
        for stage in &self.stages {
            value = match stage {
                Stage::Project(projection) => projection.apply_pipeline(&value)?,
                Stage::Replace(expression) => expression
                    .evaluate(&value, None)?
                    .filter(|value| value.fields().is_some())
                    .ok_or_else(|| {
                        Error::new(
                            40228,
                            "Location40228",
                            "replacement root must evaluate to an object",
                        )
                    })?,
                Stage::Forbidden => unreachable!(),
            };
        }
        // The reference accepts deep intermediate documents. The final BSON
        // serialization allows 180 container levels on the pinned server.
        if value.depth() > 180 {
            return Err(Error::new(
                15,
                "Overflow",
                "updated document exceeds the BSON nesting limit",
            ));
        }
        if value.bytes() > 125 * 1024 * 1024 {
            return Err(Error::new(
                13548,
                "Location13548",
                "updated document exceeds the BSON buffer limit",
            ));
        }
        let Bson::Document(document) = value.materialize(crate::expression::MAX_RESULT_BYTES)?
        else {
            unreachable!()
        };
        Ok(document)
    }
}
