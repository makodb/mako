//! Validation that precedes a deployment-specific aggregation error on a
//! standalone process. These requests must never open an ordinary data cursor.
use crate::{
    bson_diagnostic,
    ddl_request::{unknown, wrong_type},
    error::{Error, Result},
    expression_value::Value,
};
use bson::{spec::BinarySubtype, Bson, Document};
use std::cell::Cell;

const CHANGE: &str = "$changeStream";
const DISTRIBUTION: &str = "$shardedDataDistribution";
pub(crate) const SPLIT: &str = "$changeStreamSplitLargeEvent";

// Preliminary validation also visits nested pipelines and stored views.
// Keep the startup setting local to the engine serving this command.
thread_local! {
    static RANK_FUSION: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct RankFusionScope(bool);

impl RankFusionScope {
    pub(crate) fn enter(enabled: bool) -> Self {
        Self(RANK_FUSION.replace(enabled))
    }
}

impl Drop for RankFusionScope {
    fn drop(&mut self) {
        RANK_FUSION.set(self.0);
    }
}

fn check_distribution(operand: &Bson) -> Result<()> {
    if !operand.as_document().is_some_and(Document::is_empty) {
        return Err(Error::new(
            6789100,
            "Location6789100",
            "The $shardedDataDistribution stage specification must be an empty object",
        ));
    }
    if !crate::router::active() {
        return Err(Error::new(
            6789101,
            "Location6789101",
            "The $shardedDataDistribution stage can only be run on mongoS",
        ));
    }
    Ok(())
}

pub(crate) fn distribution<'a>(
    stages: &'a [Bson],
    database: &str,
    collection: bool,
    strict: bool,
) -> Result<Option<&'a [Bson]>> {
    let Some(operand) = stages
        .first()
        .and_then(Bson::as_document)
        .and_then(|s| s.get(DISTRIBUTION))
    else {
        return Ok(None);
    };
    check_distribution(operand)?;
    if database != "admin" || collection {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "$shardedDataDistribution requires an admin database aggregation",
        ));
    }
    if strict {
        return Err(Error::new(
            323,
            "APIStrictError",
            "$shardedDataDistribution is not allowed with 'apiStrict: true'",
        ));
    }
    Ok(Some(&stages[1..]))
}

pub(crate) fn preliminary(name: &str, operand: &Bson) -> Result<()> {
    match name {
        "$rankFusion" if !RANK_FUSION.get() => Err(Error::new(
            224,
            "QueryFeatureNotAllowed",
            "$rankFusion is not allowed with the current configuration. You may need to enable the corresponding feature flag",
        )),
        CHANGE if operand.as_document().is_none() => {
            let mut message =
                b"$changeStream must take a nested object but found: $changeStream: ".to_vec();
            bson_diagnostic::value(&mut message, operand)?;
            Err(Error::from_bytes(6188500, "Location6188500", message))
        }
        _ => Ok(()),
    }
}

pub(crate) fn concern(stages: &[Bson]) -> Option<&str> {
    stages.iter().find_map(|stage| {
        let name = stage.as_document()?.keys().next()?.as_str()?;
        matches!(
            name,
            CHANGE
                | "$planCacheStats"
                | "$search"
                | "$searchMeta"
                | "$vectorSearch"
                | "$listSearchIndexes"
        )
        .then_some(name)
    })
}

fn token_error(code: i32, reason: &str, token: &Document) -> Result<()> {
    let mut message = reason.as_bytes().to_vec();
    bson_diagnostic::shared(&mut message, &Value::from_document(token.clone())?, true)?;
    Err(Error::from_bytes(
        code,
        if code == 40647 {
            "Location40647"
        } else {
            "Location40648"
        },
        message,
    ))
}

fn resume_token(token: &Document) -> Result<()> {
    if !matches!(
        token.get("_data"),
        Some(Bson::String(_) | Bson::RawString(_))
    ) {
        return token_error(
            40647,
            "Bad resume token: _data of missing or of wrong type. Expected string, got ",
            token,
        );
    }
    if let Some(value) = token.get("_typeBits") {
        if !matches!(value,Bson::Binary(binary) if binary.subtype==BinarySubtype::Generic) {
            return token_error(40648, "Bad resume token: _typeBits of wrong type ", token);
        }
    }
    Ok(())
}

pub(crate) fn change_stream_api(options: &Document, strict: bool) -> Result<()> {
    if strict {
        for key in [
            "showExpandedEvents",
            "showSystemEvents",
            "showRawUpdateDescription",
        ] {
            if options.contains_key(key) {
                return Err(Error::new(
                    323,
                    "APIStrictError",
                    format!(
                        "The '{key}' parameter to $changeStream is not supported in API Version 1"
                    ),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn change_stream_options(options: &Document, strict: bool) -> Result<()> {
    change_stream_api(options, strict)?;
    for (field, value) in options {
        let path = format!("{CHANGE}.{field}");
        match field.as_str() {
            Some(
                "showExpandedEvents"
                | "showSystemEvents"
                | "showMigrationEvents"
                | "showRawUpdateDescription"
                | "allChangesForCluster"
                | "allowToRunOnConfigDB",
            ) => {
                crate::collection_stats::parse_flag(field, value)?;
            }
            Some(
                "fullDocument"
                | "fullDocumentBeforeChange"
                | "resumeAfter"
                | "startAfter"
                | "startAtOperationTime",
            ) if matches!(value, Bson::Null | Bson::Undefined) => (),
            Some("fullDocument" | "fullDocumentBeforeChange") => {
                let text = value
                    .as_str()
                    .ok_or_else(|| wrong_type(&path, value, "string"))?;
                let valid = matches!(text, "whenAvailable" | "required")
                    || if field == "fullDocument" {
                        matches!(text, "default" | "updateLookup")
                    } else {
                        text == "off"
                    };
                if !valid {
                    return Err(Error::bad_value(format!(
                        "Enumeration value '{text}' for field '{path}' is not a valid value."
                    )));
                }
            }
            Some("resumeAfter" | "startAfter") => {
                let token = value
                    .as_document()
                    .ok_or_else(|| wrong_type(&path, value, "object"))?;
                resume_token(token)?;
            }
            Some("startAtOperationTime") => {
                if !matches!(value, Bson::Timestamp(_)) {
                    return Err(wrong_type(&path, value, "timestamp"));
                }
            }
            _ => return Err(unknown(CHANGE, field)),
        }
    }
    Ok(())
}

fn change_stream(options: &Document, strict: bool) -> Result<bool> {
    change_stream_options(options, strict)?;
    Err(Error::new(
        40573,
        "Location40573",
        "The $changeStream stage is only supported on replica sets",
    ))
}

pub(crate) fn search_disabled(index: bool) -> Error {
    let prefix = if index {
        "Using Atlas Search Database Commands and the $listSearchIndexes aggregation stage requires additional configuration. Please connect to Atlas or an AtlasCLI local deployment to enable. "
    } else {
        "Using $search and $vectorSearch aggregation stages requires additional configuration. Please connect to Atlas or an AtlasCLI local deployment to enable."
    };
    Error::new(31082,"SearchNotEnabled",format!("{prefix}For more information on how to connect, see https://dochub.mongodb.org/core/atlas-cli-deploy-local-reqs."))
}

/// A valid split stage needs the full pipeline parsed before its placement
/// can be checked. Other restricted stages fail during stage construction.
pub(crate) fn parse(name: &str, operand: &Bson, strict: bool) -> Result<bool> {
    match name {
        CHANGE => change_stream(
            operand.as_document().expect("checked in preliminary parse"),
            strict,
        ),
        DISTRIBUTION => {
            check_distribution(operand)?;
            Err(Error::new(
                40602,
                "Location40602",
                "$shardedDataDistribution must be the first stage in a database pipeline",
            ))
        }
        SPLIT | "$search" | "$searchMeta" | "$vectorSearch" | "$listSearchIndexes" => {
            if strict {
                return Err(Error::new(
                    323,
                    "APIStrictError",
                    format!("{name} is not allowed with 'apiStrict: true' in API Version 1"),
                ));
            }
            if name != SPLIT {
                return Err(search_disabled(name == "$listSearchIndexes"));
            }
            if !operand.as_document().is_some_and(Document::is_empty) {
                return Err(Error::new(
                    7182800,
                    "Location7182800",
                    "$changeStreamSplitLargeEvent spec should be an empty object",
                ));
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub(crate) fn split_error(values: &[Bson], missing_collection: bool) -> Error {
    if missing_collection {
        let first = values[0].as_document().unwrap().keys().next().unwrap();
        Error::new(
            73,
            "InvalidNamespace",
            format!("{{aggregate: 1}} is not valid for '{first}'; a collection is required."),
        )
    } else {
        Error::new(
            20,
            "IllegalOperation",
            "$changeStreamSplitLargeEvent can only be used in a $changeStream pipeline",
        )
    }
}
