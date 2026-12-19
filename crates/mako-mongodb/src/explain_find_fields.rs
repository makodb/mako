//! The nested find request is typed before outer explain help and execution.
//! Generic API/session fields inside it are descriptive, not operation metadata.
use crate::{
    ddl_request::{unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
};
use bson::Bson;

pub(super) fn validate(fields: &Fields<'_>) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for field in fields.0.iter().skip(1) {
        let key = field.name.as_str();
        let value = field.value.as_ref();
        let path = format!("FindCommandRequest.{}", field.name);
        match key {
            Some("filter" | "projection" | "sort" | "collation" | "min" | "max") => {
                if !matches!(value, Bson::Document(_)) {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!("Expected field {}to be of type object", field.name),
                    ));
                }
            }
            Some("let" | "readConcern") => {
                if field.is_null() {
                    continue;
                }
                if !matches!(value, Bson::Document(_)) {
                    return Err(wrong_type(&path, value, "object"));
                }
            }
            Some("hint") => {
                if !matches!(
                    value,
                    Bson::String(_) | Bson::RawString(_) | Bson::Document(_)
                ) {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        "Hint must be a string or an object",
                    ));
                }
            }
            Some("skip" | "limit" | "batchSize" | "maxTimeMS") => {
                if field.is_null() {
                    continue;
                }
                if !matches!(
                    value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                ) {
                    return Err(wrong_types(&path, value, "double, long, decimal, int"));
                }
            }
            Some("oplogReplay") if !matches!(value, Bson::Boolean(_)) => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "Expected field oplogReplayto be of type object",
                ));
            }
            Some(
                "singleBatch"
                | "allowDiskUse"
                | "returnKey"
                | "showRecordId"
                | "noCursorTimeout"
                | "tailable"
                | "awaitData"
                | "allowPartialResults"
                | "oplogReplay",
            ) => {
                if !matches!(value, Bson::Boolean(_)) {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "Field '{}' should be a boolean value, but found: {}",
                            field.name,
                            crate::command::bson_type_name(value)
                        ),
                    ));
                }
            }
            Some(name) if crate::request_metadata::FIELDS.contains(&name) => continue,
            _ => return Err(unknown("FindCommandRequest", &field.name)),
        }
        field.check_duplicate(&mut seen, "FindCommandRequest")?;
        if key == Some("maxTimeMS") {
            crate::read_deadline::idl("find", value)?;
        }
        if matches!(key, Some("skip" | "limit" | "batchSize")) {
            if let Some(number) = crate::key::numeric_i64(value)?.filter(|number| *number < 0) {
                return Err(Error::bad_value(format!(
                    "BSON field '{}' value must be >= 0, actual value '{number}'",
                    field.name
                )));
            }
        }
    }
    let parameter = fields
        .0
        .first()
        .ok_or_else(|| crate::ddl_request::missing("FindCommandRequest.find"))?;
    if !matches!(*parameter.value, Bson::String(_) | Bson::RawString(_)) {
        return Err(Error::new(
            14,
            "TypeMismatch",
            format!(
                "collection name has invalid type {}",
                crate::command::bson_type_name(&parameter.value)
            ),
        ));
    }
    Ok(())
}
