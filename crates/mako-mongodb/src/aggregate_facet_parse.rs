//! Validate every branch envelope before constructing independent pipelines.
use super::{Branch, Facet};
use crate::{
    aggregate::Pipeline,
    command::bson_type_name,
    error::{Error, Result},
    expression::{Context, Expression},
};
use bson::{Bson, FieldName};

fn shape(operand: &Bson) -> Result<Vec<(FieldName, Vec<Bson>)>> {
    let Some(fields) = operand.as_document().filter(|fields| !fields.is_empty()) else {
        let mut message =
            b"the $facet specification must be a non-empty object, but found: $facet: ".to_vec();
        crate::bson_diagnostic::value(&mut message, operand)?;
        return Err(Error::from_bytes(40169, "Location40169", message));
    };
    let mut branches = Vec::new();
    for (name, value) in fields {
        validate_name(name).map_err(|error| {
            error.with_context(
                "$facet pipeline names must follow the naming rules of field path expressions.",
            )
        })?;
        let Some(stages) = value.as_array() else {
            let mut message = b"arguments to $facet must be arrays, ".to_vec();
            message.extend_from_slice(name.as_bytes());
            message.extend_from_slice(format!(" is type {}", bson_type_name(value)).as_bytes());
            return Err(Error::from_bytes(40170, "Location40170", message));
        };
        for (index, stage) in stages.iter().enumerate() {
            if stage.as_document().is_none() {
                let mut message =
                    b"elements of arrays in $facet spec must be non-empty objects, ".to_vec();
                message.extend_from_slice(name.as_bytes());
                message.extend_from_slice(
                    format!(
                        " argument contained an element of type {}: {index}: ",
                        bson_type_name(stage)
                    )
                    .as_bytes(),
                );
                crate::bson_diagnostic::value(&mut message, stage)?;
                return Err(Error::from_bytes(40171, "Location40171", message));
            }
        }
        branches.push((name.clone(), stages.clone()));
    }
    Ok(branches)
}

fn validate_name(name: &FieldName) -> Result<()> {
    let name = name.as_bytes();
    if name.is_empty() {
        return Err(Error::new(
            15998,
            "Location15998",
            "FieldPath field names may not be empty strings.",
        ));
    }
    if name.starts_with(b"$")
        && !matches!(
            name,
            b"$ref"
                | b"$id"
                | b"$db"
                | b"$sortKey"
                | b"$recordId"
                | b"$searchScore"
                | b"$searchSortValues"
        )
    {
        return Err(Error::from_bytes(
            16410,
            "Location16410",
            [
                b"FieldPath field names may not start with '$', given '".as_slice(),
                name,
                b"'.",
            ]
            .concat(),
        ));
    }
    if name.contains(&b'.') {
        return Err(Error::from_bytes(
            16412,
            "Location16412",
            [
                b"FieldPath field names may not contain '.', given '".as_slice(),
                name,
                b"'.",
            ]
            .concat(),
        ));
    }
    Ok(())
}

fn envelopes(stages: &[Bson]) -> Result<()> {
    crate::pipeline_stage::validate_envelope(stages)?;
    for stage in stages {
        let (name, operand) = stage.as_document().unwrap().iter().next().unwrap();
        if name == "$facet" {
            for (_, branch) in shape(operand)? {
                envelopes(&branch)?;
            }
        } else if name == "$lookup" || name == "$unionWith" {
            if let Some(branch) = operand
                .as_document()
                .and_then(|spec| spec.get_array("pipeline").ok())
            {
                envelopes(branch)?;
            }
        }
    }
    Ok(())
}

fn placement(name: &FieldName) -> Error {
    Error::new(
        40600,
        "Location40600",
        format!("{name} is not allowed to be used within a $facet stage"),
    )
}

// These stages cannot execute in a facet. The validators for their standalone
// execution remain separate work; recognize their ordinary valid operand forms.
fn forbidden(name: &str, operand: &Bson, context: &Context) -> Result<bool> {
    if crate::deployment_stage::parse(name, operand, context.api_strict())? {
        return Ok(true);
    }
    match name {
        "$documents" => {
            Expression::parse(operand, context)?;
            Ok(true)
        }
        "$out" | "$merge"
            if operand
                .as_string_bytes()
                .is_some_and(|name| !name.is_empty() && !name.contains(&0)) =>
        {
            Ok(true)
        }
        "$indexStats" => {
            crate::collection_source::Kind::Index.validate(operand, context.api_strict())?;
            Ok(true)
        }
        "$planCacheStats" => {
            crate::collection_source::Kind::PlanCache.validate(operand, context.api_strict())?;
            Ok(true)
        }
        "$collStats"
            if operand
                .as_document()
                .is_some_and(|fields| fields.is_empty()) =>
        {
            Ok(true)
        }
        "$geoNear" => {
            crate::geo::stage::Source::parse(operand, context, false)?;
            Ok(true)
        }
        "$currentOp" => Err(Error::new(
            73,
            "InvalidNamespace",
            "$currentOp must be run against the 'admin' database with {aggregate: 1}",
        )),
        _ => Ok(false),
    }
}

impl Facet {
    pub(crate) fn parse(
        operand: &Bson,
        context: &Context,
        allow_disk: bool,
        collection_source: bool,
    ) -> Result<Self> {
        let raw = shape(operand)?;
        for (_, stages) in &raw {
            envelopes(stages)?;
        }
        let context = context.for_lookup_pipeline();
        let mut branches = Vec::new();
        for (name, stages) in raw {
            let mut context = context.clone();
            if stages.len() > 1000 {
                return Err(Error::new(
                    7749501,
                    "Location7749501",
                    "Pipeline length must be no longer than 1000 stages.",
                ));
            }
            let mut parsed = Vec::new();
            let mut blocked = None;
            for stage in stages {
                let (stage_name, operand) = stage.as_document().unwrap().iter().next().unwrap();
                if let Some(
                    key @ (crate::query_source::SETTINGS
                    | crate::query_source::STATS
                    | crate::query_source::SAMPLED),
                ) = stage_name.as_str()
                {
                    crate::query_source::validate(key, operand, &context, collection_source)?;
                    blocked.get_or_insert_with(|| stage_name.clone());
                    continue;
                }
                if stage_name == crate::storage::list_catalog::NAME {
                    crate::storage::list_catalog::validate(
                        operand,
                        context.database(),
                        collection_source,
                        context.api_strict(),
                    )?;
                    blocked.get_or_insert_with(|| stage_name.clone());
                    continue;
                }
                if stage_name == crate::storage::catalog_stage::NAME {
                    crate::storage::catalog_stage::Request::parse(
                        operand,
                        collection_source,
                        context.api_strict(),
                    )?;
                    blocked.get_or_insert_with(|| crate::storage::catalog_stage::EXPANDED.into());
                    continue;
                }
                if forbidden(stage_name.as_str().unwrap(), operand, &context)? {
                    blocked.get_or_insert_with(|| stage_name.clone());
                    if stage_name == "$geoNear" {
                        context = context.with_proximity(true);
                    }
                    continue;
                }
                let next = Pipeline::parse_stages(
                    std::slice::from_ref(&stage),
                    &context,
                    allow_disk,
                    true,
                )?;
                if next.iter().any(|stage| !stage.allowed_inside_facet()) {
                    blocked.get_or_insert_with(|| stage_name.clone());
                }
                parsed.extend(next);
            }
            super::super::validate_expanded_length(&parsed, 0)?;
            if let Some(name) = blocked {
                return Err(placement(&name));
            }
            branches.push(Branch {
                name,
                parsed,
                pipeline: None,
                explain: None,
                rows: Vec::new(),
                done: false,
            });
        }
        Ok(Self {
            branches,
            input: Vec::new(),
            input_bytes: 0,
            result_bytes: 0,
            resume: 0,
            output: None,
            done: false,
        })
    }
}
