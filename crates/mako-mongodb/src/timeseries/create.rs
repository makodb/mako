//! Create-time constraints specific to a time-series namespace.
use super::*;
use crate::collection_validation_options::Options;

pub(crate) const EXTRA_FIELDS: &[&str] = &[
    "storageEngine",
    "indexOptionDefaults",
    "changeStreamPreAndPostImages",
    "recordIdsReplicated",
    "temp",
];

fn engine(doc: &Document) -> Result<()> {
    for (key, value) in doc {
        let options = value.as_document().ok_or_else(|| {
            Error::bad_value(format!(
                "'storageEngine.{key}' has to be an embedded document."
            ))
        })?;
        if key != "wiredTiger" {
            return Err(invalid(format!(
                "{key} is not a registered storage engine for this server"
            )));
        }
        for (key, value) in options {
            if key != "configString" {
                return Err(invalid(format!("'{key}' is not a supported option.")));
            }
            if value.as_str().is_none() {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "'configString' must be a string.",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn storage(field: &str, value: &Bson, metadata: &mut Document) -> Result<()> {
    let path = format!("create.{field}");
    let data = value
        .as_document()
        .ok_or_else(|| wrong_type(&path, value, "object"))?;
    if field == "indexOptionDefaults" {
        for (key, value) in data {
            if key != "storageEngine" {
                return Err(unknown(&path, key));
            }
            engine(value.as_document().ok_or_else(|| {
                wrong_type("create.indexOptionDefaults.storageEngine", value, "object")
            })?)?;
        }
    } else {
        engine(data)?;
    }
    if !data.is_empty() {
        metadata.insert(field, data);
    }
    Ok(())
}

pub(crate) fn field(
    key: &bson::FieldName,
    value: &Bson,
    strict: bool,
    options: &mut Options,
) -> Result<bool> {
    let Some(name) = key.as_str() else {
        return Ok(false);
    };
    if name == "clusteredIndex"
        && !matches!(value, Bson::Document(_) | Bson::Null | Bson::Undefined)
    {
        if crate::write_concern::safe_bool("create.clusteredIndex", value, "")? == Some(false) {
            return Err(invalid("Invalid option 'clusteredIndex: false': clustered index can't be disabled for timeseries collection"));
        }
        return Ok(true);
    }
    if !EXTRA_FIELDS.contains(&name) {
        return Ok(false);
    }
    if matches!(value, Bson::Null | Bson::Undefined) {
        return Ok(true);
    }
    let path = format!("create.{name}");
    match name {
        "temp" | "recordIdsReplicated" => {
            crate::write_concern::safe_bool(&path, value, "double, int, bool, decimal, long")?;
            if name == "temp" {
                return Err(invalid("the 'temp' field is an invalid option"));
            }
        }
        "changeStreamPreAndPostImages" => {
            let data = value
                .as_document()
                .ok_or_else(|| wrong_type(&path, value, "object"))?;
            for (key, value) in data {
                if key != "enabled" {
                    return Err(unknown(&path, key));
                }
                if value.as_bool().is_none() {
                    return Err(wrong_type(
                        "create.changeStreamPreAndPostImages.enabled",
                        value,
                        "bool",
                    ));
                }
            }
            if data.is_empty() {
                return Err(missing("create.changeStreamPreAndPostImages.enabled"));
            }
        }
        _ => storage(name, value, &mut options.storage)?,
    }
    if strict {
        return Err(Error::new(
            323,
            "APIStrictError",
            format!("BSON field '{path}' is not allowed with apiStrict:true."),
        ));
    }
    Ok(true)
}

/// Materialize only the physical collection's cluster key and validator.
/// These fields are implicit and cannot be supplied by the caller.
pub(crate) fn configure(
    command: &Document,
    database: &str,
    collection: &str,
    series: &Series,
    options: &mut Options,
) -> Result<()> {
    series.validate_names(database, collection)?;
    for field in [
        "capped",
        "autoIndexId",
        "validator",
        "validationLevel",
        "validationAction",
        "viewOn",
        "idIndex",
        "clusteredIndex",
        "changeStreamPreAndPostImages",
        "recordIdsReplicated",
    ] {
        if field == "capped" && options.capped.enabled != Some(true) {
            continue;
        }
        if !matches!(
            command.get(field),
            None | Some(Bson::Null | Bson::Undefined)
        ) {
            return Err(invalid(format!(
                "{database}.{collection}: 'timeseries' is not allowed with '{field}'"
            )));
        }
    }
    options.clustered.validate_expiration(true)?;
    configure_bucket(series, options);
    Ok(())
}

pub(crate) fn configure_bucket(series: &Series, options: &mut Options) {
    options.clustered.index = Some(doc! {"v":2,"key":{"_id":1},"name":"_id_","unique":true});
    options.validator = Some(series.validator());
    options.series = Some(series.clone());
}
