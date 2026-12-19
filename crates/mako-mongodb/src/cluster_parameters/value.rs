//! IDL value types and special validators for Community 8.0 cluster parameters.
use super::*;
use crate::ddl_request::unknown as unknown_field;

const IMAGE: &str = "changeStreamOptions";
const FLE: &str = "fleCompactionOptions";
const PARAM: &str = "ClusterServerParameter";
const PRE: &str = "preAndPostImages";
const EXPIRE: &str = "expireAfterSeconds";

pub(super) const NAMES: &[&str] = &[
    "addOrRemoveShardInProgress",
    IMAGE,
    "changeStreams",
    "configServerReadPreferenceForCatalogQueries",
    "ddlLockOptimisticRecoveryWaitTimeout",
    "defaultMaxTimeMS",
    FLE,
    "internalQueryCutoffForSampleFromRandomCursor",
    "pauseMigrationsDuringMultiUpdates",
    "shardedClusterCardinalityForDirectConns",
];

pub(super) fn defaults(name: &str) -> Document {
    let mut output = doc! {"_id":name};
    let fields = match name {
        "addOrRemoveShardInProgress" => doc! {"inProgress":false},
        IMAGE => doc! {PRE:{EXPIRE:"off"}},
        "changeStreams" => doc! {EXPIRE:3600i64},
        "configServerReadPreferenceForCatalogQueries" => doc! {"mustAlwaysUseNearest":false},
        "ddlLockOptimisticRecoveryWaitTimeout" => doc! {"timeInMs":100i64},
        "defaultMaxTimeMS" => doc! {"readOperations":0i64},
        FLE => {
            doc! {"maxCompactionSize":268435456,"maxAnchorCompactionSize":268435456,"maxESCEntriesPerCompactionDelete":350000}
        }
        "internalQueryCutoffForSampleFromRandomCursor" => doc! {"sampleCutoff":0.05},
        "pauseMigrationsDuringMultiUpdates" => doc! {"enabled":false},
        "shardedClusterCardinalityForDirectConns" => doc! {"hasTwoOrMoreShards":false},
        _ => unreachable!("validated parameter name"),
    };
    output.extend(fields);
    output
}

fn duplicate_time(prefix: &str) -> Error {
    Error::new(
        40413,
        "IDLDuplicateField",
        format!("BSON field '{prefix}.{TIME}' is a duplicate field"),
    )
}

fn image_parse(mut error: Error) -> Error {
    let mut message = b"Failed parsing new changeStreamOptions value".to_vec();
    message.append(&mut error.message);
    Error::from_bytes(2, "BadValue", message)
}

fn images(options: &Fields<'_>) -> Result<Document> {
    let pre = options
        .0
        .iter()
        .find(|f| f.name == PRE)
        .ok_or_else(|| image_parse(missing("changeStreamOptions.preAndPostImages")))?;
    let missing_expiration = || image_parse(missing("changeStreamOptions.expireAfterSeconds"));
    if pre.value.as_array().is_some() {
        return Err(missing_expiration());
    }
    let fields = pre.document(PRE).map_err(|_| {
        image_parse(Error::bad_value(
            "invalid parameter: expected an object (preAndPostImages)",
        ))
    })?;
    let expiration = fields
        .0
        .iter()
        .find(|f| f.name == EXPIRE)
        .ok_or_else(missing_expiration)?;
    let value = match expiration.value.as_ref() {
        Bson::String(s) if s == "off" => Bson::String(s.clone()),
        Bson::String(_) => {
            return Err(Error::bad_value(
                "Non-numeric value of 'expireAfterSeconds' should be 'off'",
            ))
        }
        value => {
            let seconds = crate::key::numeric_i64(value)?.ok_or_else(|| {
                image_parse(wrong_types(
                    "changeStreamOptions.preAndPostImages.expireAfterSeconds",
                    value,
                    "",
                ))
            })?;
            if seconds <= 0 {
                return Err(Error::bad_value(
                    "Numeric value of 'expireAfterSeconds' should be positive",
                ));
            }
            Bson::Int64(seconds)
        }
    };
    for (list, prefix, allowed) in [
        (options, IMAGE, PRE),
        (&fields, "changeStreamOptions.preAndPostImages", EXPIRE),
    ] {
        let mut seen = HashSet::new();
        for field in &list.0 {
            if field.name == TIME && prefix == IMAGE {
                return Err(image_parse(duplicate_time(IMAGE)));
            }
            if field.name != allowed {
                return Err(image_parse(unknown_field(prefix, &field.name)));
            }
            field
                .check_duplicate(&mut seen, prefix)
                .map_err(image_parse)?;
        }
    }
    Ok(doc! {"_id":IMAGE,PRE:{EXPIRE:value}})
}

fn duration(value: &Bson) -> Result<Bson> {
    if let Some(number) = crate::key::numeric_integer(value)? {
        return Ok(Bson::Int64(number));
    }
    let error = match value {
        Bson::Double(v) if v.is_nan() => "Expected an integer, but found NaN in",
        Bson::Double(v) if v.is_finite() && v.fract() != 0.0 => "Expected an integer",
        Bson::Double(_) | Bson::Decimal128(_) => "Cannot represent as a 64-bit integer",
        _ => {
            return Err(Error::bad_value(format!(
                "Duration value must be numeric, got: {}",
                crate::command::bson_type_name(value)
            )))
        }
    };
    let mut message = format!("{error}: timeInMs: ").into_bytes();
    crate::bson_diagnostic::value(&mut message, value)?;
    Err(Error::from_bytes(9, "FailedToParse", message))
}

fn bound(key: &str, limit: &str, value: impl std::fmt::Display) -> Error {
    Error::bad_value(format!(
        "BSON field '{key}' value must be {limit}, actual value '{value}'"
    ))
}

fn field_value(key: &str, path: &str, value: &Bson) -> Result<Bson> {
    match key {
        "timeInMs" => duration(value),
        EXPIRE | "readOperations" => {
            let n = crate::key::numeric_i64(value)?.ok_or_else(|| {
                wrong_types(
                    path,
                    value,
                    if key == EXPIRE {
                        "double, long, int, decimal"
                    } else {
                        "double, decimal, long, int"
                    },
                )
            })?;
            if key != EXPIRE && n < 0 {
                return Err(bound(key, ">= 0", n));
            }
            Ok(Bson::Int64(n))
        }
        "maxCompactionSize" | "maxAnchorCompactionSize" | "maxESCEntriesPerCompactionDelete" => {
            let size = value
                .as_i32()
                .ok_or_else(|| wrong_type(path, value, "int"))?;
            if size <= 0 {
                return Err(bound(key, "> 0", size));
            }
            Ok(Bson::Int32(size))
        }
        "sampleCutoff" => {
            let cutoff = value
                .as_f64()
                .ok_or_else(|| wrong_type(path, value, "double"))?;
            if cutoff <= 0.0 || cutoff.is_nan() {
                return Err(bound(
                    key,
                    "> 0",
                    crate::bson_diagnostic::stream_double(cutoff),
                ));
            }
            if cutoff > 1.0 {
                return Err(bound(
                    key,
                    "<= 1",
                    crate::bson_diagnostic::stream_double(cutoff),
                ));
            }
            Ok(Bson::Double(cutoff))
        }
        _ => value
            .as_bool()
            .map(Bson::Boolean)
            .ok_or_else(|| wrong_type(path, value, "bool")),
    }
}

fn parse(name: &str, options: &Fields<'_>) -> Result<Document> {
    let mut output = defaults(name);
    let mut seen = HashSet::new();
    for field in &options.0 {
        if field.name == TIME {
            return Err(duplicate_time(PARAM));
        }
        let key = field
            .name
            .as_str()
            .filter(|k| output.contains_key(*k))
            .ok_or_else(|| unknown_field(PARAM, &field.name))?;
        if !field.is_null() || key == "timeInMs" {
            let normalized = field_value(key, &format!("{PARAM}.{key}"), &field.value)?;
            output.insert(key, normalized);
        }
        field.check_duplicate(&mut seen, PARAM)?;
    }
    Ok(output)
}

pub(super) fn normalize(name: &str, options: &Fields<'_>) -> Result<Document> {
    if name == IMAGE {
        return images(options);
    }
    if name == FLE {
        let allowed = defaults(name);
        for field in &options.0 {
            if field.name != TIME && !allowed.contains_key(&field.name) {
                let mut message = b"Unknown field name: '".to_vec();
                message.extend_from_slice(field.name.as_bytes());
                message.push(b'\'');
                return Err(Error::from_bytes(40415, "IDLUnknownField", message));
            }
        }
    }
    let output = parse(name, options)
        .map_err(|e| e.with_context(&format!("Failed parsing ClusterServerParameter '{name}'")))?;
    if output.get_i64(EXPIRE).is_ok_and(|n| n <= 0) {
        return Err(Error::bad_value(
            "Expected a positive integer for 'expireAfterSeconds' field",
        ));
    }
    Ok(output)
}
