//! Query diagnostics on the standalone Community Server configuration.
//! No cluster query settings can be installed here. The 8.0 default query
//! statistics sampling rate is zero, so both sources start with no rows.
use crate::{
    aggregate::Pipeline,
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    expression::Context,
};
use bson::{spec::BinarySubtype, Bson};

pub(crate) const SETTINGS: &str = "$querySettings";
pub(crate) const STATS: &str = "$queryStats";
const TRANSFORM: &str = "$queryStats.transformIdentifiers";

fn transform(value: &Bson) -> Result<()> {
    let spec = value
        .as_document()
        .ok_or_else(|| wrong_type(TRANSFORM, value, "object"))?;
    let mut algorithm = None;
    let mut length = None;
    for (name, value) in spec {
        match name.as_str() {
            Some("algorithm" | "hmacKey") if matches!(value, Bson::Null | Bson::Undefined) => (),
            Some("algorithm") => {
                let path = "$queryStats.transformIdentifiers.algorithm";
                let name = value
                    .as_str()
                    .ok_or_else(|| wrong_type(path, value, "string"))?;
                if !matches!(name, "hmac-sha-256" | "none") {
                    return Err(Error::bad_value(format!(
                        "Enumeration value '{name}' for field '{path}' is not a valid value."
                    )));
                }
                algorithm = Some(name);
            }
            Some("hmacKey") => {
                let bytes = crate::session::binary(
                    "$queryStats.transformIdentifiers.hmacKey",
                    value,
                    BinarySubtype::Sensitive,
                )?;
                length = Some(bytes.len());
            }
            _ => return Err(unknown(TRANSFORM, name)),
        }
    }
    match algorithm {
        None => return Err(missing("$queryStats.transformIdentifiers.algorithm")),
        Some("none") => {
            return Err(Error::new(
                9,
                "FailedToParse",
                "Algorithm specified but found no valid algorithm",
            ))
        }
        _ => (),
    }
    let length = length.ok_or_else(|| Error::new(9,"FailedToParse","The 'hmacKey' parameter of the $queryStats stage must be specified when applying the hmac-sha-256 algorithm"))?;
    if length < 32 {
        return Err(Error::bad_value(format!(
            "hmacKey must be greater than or equal to 32 bytes, found length: {length}"
        )));
    }
    Ok(())
}

// These checks happen during the preliminary pipeline parse, before
// read concern and Stable API rules, including inside subpipelines.
pub(crate) fn preliminary(name: &str, operand: &Bson) -> Result<()> {
    match name {
        "$listSampledQueries" => {
            if operand.as_document().is_none() {
                let mut message = b"$listSampledQueries must take a nested object but found: $listSampledQueries: ".to_vec();
                crate::bson_diagnostic::value(&mut message, operand)?;
                return Err(Error::from_bytes(6876000, "Location6876000", message));
            }
            return Err(Error::new(
                20,
                "IllegalOperation",
                "$listSampledQueries is not supported on a standalone mongod",
            ));
        }
        SETTINGS if operand.as_document().is_none() => {
            return Err(Error::new(
                7746800,
                "Location7746800",
                "$querySettings stage expects a document as argument",
            ))
        }
        STATS => {
            let spec = operand.as_document().ok_or_else(|| {
                Error::new(
                    9,
                    "FailedToParse",
                    format!(
                        "$queryStats value must be an object. Found: {}",
                        bson_type_name(operand)
                    ),
                )
            })?;
            for (key, value) in spec {
                if key != "transformIdentifiers" {
                    return Err(unknown(STATS, key));
                }
                if !matches!(value, Bson::Null | Bson::Undefined) {
                    transform(value)?;
                }
            }
        }
        _ => (),
    }
    Ok(())
}

pub(crate) fn validate(
    name: &str,
    operand: &Bson,
    context: &Context,
    collection: bool,
) -> Result<()> {
    if context.api_strict() {
        return Err(Error::new(
            323,
            "APIStrictError",
            format!("{name} is not allowed with 'apiStrict: true' in API Version 1"),
        ));
    }
    if name == STATS {
        if collection || context.database() != "admin" {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "$queryStats must be run against the 'admin' database with {aggregate: 1}",
            ));
        }
    } else {
        for (key, value) in operand.as_document().expect("validated settings operand") {
            if key != "showDebugQueryShape" {
                return Err(unknown(SETTINGS, key));
            }
            crate::collection_stats::parse_flag(key, value)?;
        }
    }
    Ok(())
}

fn namespace() -> Error {
    Error::new(
        73,
        "InvalidNamespace",
        "'$querySettings' can only be run with {aggregate: 1}",
    )
}

fn placement(name: &str) -> Error {
    Error::new(
        40602,
        "Location40602",
        format!("{name} is only valid as the first stage in a pipeline"),
    )
}

pub(crate) fn nested(
    name: &str,
    operand: &Bson,
    context: &Context,
    collection: bool,
) -> Result<()> {
    validate(name, operand, context, collection)?;
    Err(if collection {
        namespace()
    } else {
        placement(name)
    })
}

pub(crate) fn source(
    stages: &[Bson],
    collection: bool,
    context: &Context,
    allow_disk: bool,
) -> Result<Option<Pipeline>> {
    let mut source = None;
    let mut misplaced = None;
    for (i, stage) in stages.iter().enumerate() {
        let (key, value) = stage.as_document().unwrap().iter().next().unwrap();
        let Some(name @ (SETTINGS | STATS)) = key.as_str() else {
            continue;
        };
        validate(name, value, context, collection)?;
        if i == 0 {
            source = Some(name);
        } else {
            misplaced.get_or_insert(name);
        }
    }
    if let Some(name) = misplaced {
        let first = stages[0].as_document().unwrap().keys().next().unwrap();
        if collection && (source.is_some() || first == "$documents") {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("'{first}' can only be run with {{aggregate: 1}}"),
            ));
        }
        if !collection
            && source.is_none()
            && !matches!(
                first.as_str(),
                Some("$documents" | "$listLocalSessions" | "$listClusterCatalog" | "$listCatalog")
            )
        {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("{{aggregate: 1}} is not valid for '{first}'; a collection is required."),
            ));
        }
        return Err(placement(name));
    }
    if source.is_none() {
        return Ok(None);
    }
    let pipeline = Pipeline::parse_external(&stages[1..], context, allow_disk);
    if collection
        && pipeline
            .as_ref()
            .err()
            .is_none_or(|error| error.code == 40602)
    {
        return Err(namespace());
    }
    pipeline.map(Some)
}
