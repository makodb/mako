//! Update pipelines execute against an in-memory snapshot and publish only the
//! final document through the existing per-document storage transaction.
use crate::{
    error::{Error, Result},
    expression::Context,
    expression_value::Value,
    pipeline_stage::Transform,
};
use bson::{Bson, Document};

pub(crate) struct Pipeline {
    stages: Vec<Stage>,
}

enum Stage {
    Transform(Transform),
    Forbidden,
}

impl Pipeline {
    /// Stage shape and name errors are parsed per statement. The command
    /// reports them after honoring the batch's ordered execution flag.
    pub fn validate_envelope(values: &[Bson]) -> Result<()> {
        crate::pipeline_stage::validate_envelope(values)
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
            if let Some(transform) = Transform::parse(name, operand, context)? {
                stages.push(Stage::Transform(transform));
                continue;
            }
            stages.push(match name.as_str() {
                Some("$match") => {
                    let query = operand.as_document().ok_or_else(|| {
                        Error::new(15959, "Location15959", "$match needs an object")
                    })?;
                    crate::query::Query::validate_unoptimized(query, context)?;
                    Stage::Forbidden
                }
                Some("$sort") => {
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
                Stage::Transform(transform) => transform.apply(&value)?,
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
