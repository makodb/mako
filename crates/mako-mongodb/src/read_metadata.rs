//! Shared read routing, consistency validation and processing deadlines.
use crate::{
    command::bson_type_name,
    ddl_request::{missing, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::{Field, Fields},
};
use bson::{doc, Bson, Document, Timestamp};

fn invalid(message: impl Into<String>) -> Error {
    Error::new(72, "InvalidOptions", message)
}

use crate::ddl_request::unknown;

fn enumeration<'a>(path: &str, value: &'a Bson, allowed: &[&str]) -> Result<Option<&'a str>> {
    match value {
        Bson::Null | Bson::Undefined => Ok(None),
        Bson::String(name) if allowed.contains(&name.as_str()) => Ok(Some(name)),
        Bson::String(name) => Err(Error::bad_value(format!(
            "Enumeration value '{name}' for field '{path}' is not a valid value."
        ))),
        Bson::RawString(name) => {
            let mut message = b"Enumeration value '".to_vec();
            message.extend_from_slice(name);
            message.extend_from_slice(
                format!("' for field '{path}' is not a valid value.").as_bytes(),
            );
            Err(Error::from_bytes(2, "BadValue", message))
        }
        value => Err(wrong_type(path, value, "string")),
    }
}

pub(crate) fn read_preference(value: &Bson) -> Result<()> {
    let preference = value.as_document().ok_or_else(|| {
        Error::new(
            14,
            "TypeMismatch",
            format!(
                "$readPreference has incorrect type: expected object but got {}",
                bson_type_name(value)
            ),
        )
    })?;
    read_preference_ordered(&Fields::borrowed(preference))
}

pub(crate) fn read_preference_field(field: &Field<'_>) -> Result<()> {
    if !matches!(*field.value, Bson::Document(_)) {
        return read_preference(&field.value);
    }
    read_preference_ordered(&field.document("readPreference")?)
}

pub(crate) fn command_preference(command: &Document, raw: Option<&[u8]>) -> Result<()> {
    if !command.contains_key("$readPreference") {
        return Ok(());
    }
    let fields = match raw {
        Some(bytes) => Fields::raw(
            bson::RawDocument::from_bytes(bytes)
                .map_err(|error| Error::bad_value(error.to_string()))?,
        )?,
        None => Fields::borrowed(command),
    };
    if let Some(field) = fields
        .0
        .iter()
        .find(|field| field.name == "$readPreference")
    {
        read_preference_field(field)?;
    }
    Ok(())
}

fn read_preference_ordered(preference: &Fields<'_>) -> Result<()> {
    let mut mode = None;
    let mut tags = None;
    let mut hedge = None;
    let mut staleness = 0;
    let mut pretargeted = None;
    let mut seen = std::collections::HashSet::new();
    for field in &preference.0 {
        let (key, value) = (&field.name, field.value.as_ref());
        if field.is_null()
            && matches!(
                key.as_str(),
                Some("mode")
                    | Some("tags")
                    | Some("hedge")
                    | Some("maxStalenessSeconds")
                    | Some("$_isPretargeted")
            )
        {
            continue;
        }
        let path = format!("readPreference.{key}");
        match key.as_str() {
            Some("mode") if value.as_string_bytes().is_none() => {
                return Err(wrong_type(&path, value, "string"))
            }
            Some("tags") if !matches!(value, Bson::Array(_)) => {
                return Err(wrong_type(&path, value, "array"))
            }
            Some("hedge") if !matches!(value, Bson::Document(_)) => {
                return Err(wrong_type(&path, value, "object"))
            }
            Some("$_isPretargeted") if !matches!(value, Bson::Boolean(_)) => {
                return Err(wrong_type(&path, value, "bool"))
            }
            Some("maxStalenessSeconds")
                if !matches!(
                    value,
                    Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
                ) =>
            {
                return Err(wrong_types(&path, value, "int, long, decimal, double"))
            }
            _ => (),
        }
        field.check_duplicate(&mut seen, "readPreference")?;
        match key.as_str() {
            Some("mode") => {
                mode = enumeration(
                    "readPreference.mode",
                    value,
                    &[
                        "primary",
                        "primaryPreferred",
                        "secondary",
                        "secondaryPreferred",
                        "nearest",
                    ],
                )?
            }
            Some("tags") => {
                tags = Some(
                    value
                        .as_array()
                        .ok_or_else(|| wrong_type("readPreference.tags", value, "array"))?,
                )
            }
            Some("hedge") => {
                let document = field.document("readPreference.hedge")?;
                let mut enabled = true;
                let mut seen = std::collections::HashSet::new();
                for field in &document.0 {
                    let (key, value) = (&field.name, field.value.as_ref());
                    if key != "enabled" {
                        return Err(unknown("readPreference.hedge", key));
                    }
                    if !matches!(value, Bson::Null | Bson::Undefined) {
                        enabled = value.as_bool().ok_or_else(|| {
                            wrong_type("readPreference.hedge.enabled", value, "bool")
                        })?;
                        field.check_duplicate(&mut seen, "readPreference.hedge")?;
                    }
                }
                hedge = Some(enabled);
            }
            Some("maxStalenessSeconds") => {
                staleness = crate::key::numeric_i64(value)?.ok_or_else(|| {
                    Error::bad_value("maxStalenessSeconds must be a non-negative integer")
                })?;
                if staleness < 0 {
                    return Err(Error::bad_value(
                        "maxStalenessSeconds must be a non-negative integer",
                    ));
                }
                if staleness == i64::MAX {
                    return Err(Error::bad_value(
                        "maxStalenessSeconds value cannot exceed 9223372036854775807",
                    ));
                }
                if staleness != 0 && staleness < 90 {
                    return Err(Error::new(
                        160,
                        "MaxStalenessOutOfRange",
                        "maxStalenessSeconds value cannot be less than 90",
                    ));
                }
            }
            Some("$_isPretargeted") => {
                pretargeted =
                    Some(value.as_bool().ok_or_else(|| {
                        wrong_type("readPreference.$_isPretargeted", value, "bool")
                    })?)
            }
            // MongoDB's read-preference IDL deliberately permits extra fields.
            _ => (),
        }
    }
    let mode = mode.ok_or_else(|| missing("readPreference.mode"))?;
    if mode == "primary" {
        if hedge == Some(true) {
            return Err(invalid(
                "cannot enable hedging for $readPreference mode \"primaryOnly\"",
            ));
        }
        if tags.is_some_and(|tags| {
            !tags.is_empty()
                && !(tags.len() == 1 && tags[0].as_document().is_some_and(Document::is_empty))
        }) {
            return Err(Error::bad_value(
                "Only empty tags are allowed with primary read preference",
            ));
        }
        if staleness != 0 {
            return Err(Error::bad_value(
                "maxStalenessSeconds can not be set for the primary mode",
            ));
        }
    }
    if pretargeted == Some(false) {
        return Err(invalid(
            "$_isPretargeted field must be true if provided; found 0",
        ));
    }
    Ok(())
}

pub(crate) fn read_concern(command: &Document, name: &str) -> Result<()> {
    let Ok(concern) = command.get_document("readConcern") else {
        return Ok(());
    };
    read_concern_ordered(&Fields::borrowed(concern), name)
}

pub(crate) fn read_concern_ordered(concern: &Fields<'_>, name: &str) -> Result<()> {
    concern_ordered(concern, Some(name), false, None)
}

/// A proposed default is parsed as data, without applying it to the command.
pub(crate) fn default_concern(concern: &Fields<'_>) -> Result<()> {
    concern_ordered(concern, None, false, None)
}

/// An ordinary causal write carries a time bound without a read level.
/// The member dispatcher admits the bound before acquiring a write batch.
pub(crate) fn write_time_bound<'a>(command: &'a Document, name: &str) -> Option<&'a Document> {
    let concern = command.get_document("readConcern").ok()?;
    // See causal.write, causal.bulk and causal.catalog. Keep the parser
    // exception and the member's wait on the exact same command domain.
    if !crate::replica::active()
        || command.contains_key("autocommit")
        || !matches!(
            name,
            "insert"
                | "update"
                | "delete"
                | "findAndModify"
                | "findandmodify"
                | "bulkWrite"
                | "create"
                | "createIndexes"
                | "drop"
                | "dropDatabase"
                | "dropIndexes"
        )
    {
        return None;
    }
    (concern.len() == 1 && concern.get_timestamp("afterClusterTime").is_ok()).then_some(concern)
}

pub(crate) fn collection_concern(command: &Document, name: &str, raw: Option<&[u8]>) -> Result<()> {
    command_concern(command, name, raw, true, None)
}

/// Distinct checks a nullish legacy concern after parsing its query. Concern
/// objects instead pass through the generic command initialization first.
pub(crate) fn distinct_concern_is_null(command: &Document, raw: Option<&[u8]>) -> Result<bool> {
    let fields = match raw {
        Some(raw) => Fields::raw(
            bson::RawDocument::from_bytes(raw)
                .map_err(|error| Error::bad_value(error.to_string()))?,
        )?,
        None => Fields::borrowed(command),
    };
    Ok(fields
        .0
        .iter()
        .find(|field| field.name == "readConcern")
        .is_some_and(|field| field.is_null()))
}

pub(crate) fn local_concern(command: &Document, name: &str, raw: Option<&[u8]>) -> Result<()> {
    command_concern(command, name, raw, false, None)
}

pub(crate) fn stage_concern(command: &Document, raw: Option<&[u8]>, stage: &str) -> Result<()> {
    command_concern(command, "aggregate", raw, false, Some(stage))
}

fn command_concern(
    command: &Document,
    name: &str,
    raw: Option<&[u8]>,
    collection: bool,
    stage: Option<&str>,
) -> Result<()> {
    let fields = match raw {
        Some(raw) => Fields::raw(
            bson::RawDocument::from_bytes(raw)
                .map_err(|error| Error::bad_value(error.to_string()))?,
        )?,
        None => Fields::borrowed(command),
    };
    // The legacy distinct parser reads the first original element. Typed
    // commands use the optional generic argument, which skips nullish values.
    let field = fields
        .0
        .iter()
        .find(|field| field.name == "readConcern" && (name == "distinct" || !field.is_null()));
    let Some(field) = field else { return Ok(()) };
    if field.is_null() {
        return Err(Error::new(
            14,
            "TypeMismatch",
            format!(
                "\"readConcern\" had the wrong type. Expected object, found {}",
                bson_type_name(&field.value)
            ),
        ));
    }
    concern_ordered(
        &field.document("readConcern")?,
        Some(name),
        collection,
        stage,
    )
}

fn concern_ordered(
    concern: &Fields<'_>,
    name: Option<&str>,
    collection: bool,
    stage: Option<&str>,
) -> Result<()> {
    let mut level = None;
    let mut provenance = None;
    let mut after = None;
    let mut at = None;
    let mut op_time = None;
    let mut seen = std::collections::HashSet::new();
    for field in &concern.0 {
        let (key, value) = (&field.name, field.value.as_ref());
        if field.is_null() && matches!(key.as_str(), Some("level") | Some("provenance")) {
            continue;
        }
        if matches!(key.as_str(), Some("level") | Some("provenance"))
            && value.as_string_bytes().is_none()
        {
            return Err(wrong_type(&format!("readConcern.{key}"), value, "string"));
        }
        field.check_duplicate(&mut seen, "readConcern")?;
        match key.as_str() {
            Some("level") => {
                level = enumeration(
                    "readConcern.level",
                    value,
                    &["local", "majority", "available", "linearizable", "snapshot"],
                )?
            }
            Some("provenance") => {
                provenance = enumeration(
                    "readConcern.provenance",
                    value,
                    &[
                        "clientSupplied",
                        "implicitDefault",
                        "customDefault",
                        "getLastErrorDefaults",
                        "internalWriteDefault",
                    ],
                )?
            }
            Some("afterClusterTime") | Some("atClusterTime") => {
                let timestamp = match value {
                    Bson::Timestamp(value) => *value,
                    value => {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            format!(
                                "\"{key}\" had the wrong type. Expected 17, found {}",
                                bson_type_name(value)
                            ),
                        ))
                    }
                };
                if key == "afterClusterTime" {
                    after = Some(timestamp);
                } else {
                    at = Some(timestamp);
                }
            }
            Some("afterOpTime") => {
                if matches!(value, Bson::Array(_)) {
                    // The legacy BSON object accessor accepts arrays. Their
                    // numeric element names do not supply the required timestamp.
                    return Err(missing("OpTimeBase.ts"));
                }
                value.as_document().ok_or_else(|| {
                    Error::new(
                        10065,
                        "Location10065",
                        "invalid parameter: expected an object (afterOpTime)",
                    )
                })?;
                let document = field.document("afterOpTime")?;
                let mut ts = None;
                let mut term = None;
                let mut seen = std::collections::HashSet::new();
                for field in &document.0 {
                    let (key, value) = (&field.name, field.value.as_ref());
                    if field.is_null() && matches!(key.as_str(), Some("ts") | Some("t")) {
                        continue;
                    }
                    match key.as_str() {
                        Some("ts") if !matches!(value, Bson::Timestamp(_)) => {
                            return Err(wrong_type("OpTimeBase.ts", value, "timestamp"))
                        }
                        Some("t")
                            if !matches!(
                                value,
                                Bson::Int32(_)
                                    | Bson::Int64(_)
                                    | Bson::Double(_)
                                    | Bson::Decimal128(_)
                            ) =>
                        {
                            return Err(wrong_types(
                                "OpTimeBase.t",
                                value,
                                "double, decimal, long, int",
                            ))
                        }
                        _ => (),
                    }
                    field.check_duplicate(&mut seen, "OpTimeBase")?;
                    match (key.as_str(), value) {
                        (_, Bson::Null | Bson::Undefined) => (),
                        (Some("ts"), Bson::Timestamp(value)) => ts = Some(*value),
                        (Some("ts"), value) => {
                            return Err(wrong_type("OpTimeBase.ts", value, "timestamp"))
                        }
                        (Some("t"), value) => {
                            let Some(value_integer) = crate::key::numeric_integer(value)? else {
                                let mut message = if matches!(value, Bson::Double(number) if number.is_nan())
                                {
                                    b"Expected an integer, but found NaN in: t: ".to_vec()
                                } else if matches!(value, Bson::Decimal128(_))
                                    || matches!(value, Bson::Double(number) if !number.is_finite() || *number < i64::MIN as f64 || *number >= -(i64::MIN as f64))
                                {
                                    b"Cannot represent as a 64-bit integer: t: ".to_vec()
                                } else {
                                    b"Expected an integer: t: ".to_vec()
                                };
                                crate::bson_diagnostic::value(&mut message, value)?;
                                return Err(Error::from_bytes(9, "FailedToParse", message));
                            };
                            term = Some(value_integer);
                        }
                        _ => (),
                    }
                }
                op_time = Some(
                    doc! {"ts": ts.ok_or_else(|| missing("OpTimeBase.ts"))?, "t": term.unwrap_or(-1)},
                );
            }
            _ => return Err(unknown("readConcern", key)),
        }
    }
    let effective_level = level.unwrap_or("local");
    if after.is_some() && op_time.is_some() {
        return Err(invalid(
            "Can not specify both afterClusterTime and afterOpTime",
        ));
    }
    if after.is_some() && at.is_some() {
        return Err(invalid("Specifying a timestamp for readConcern snapshot in a causally consistent session is not allowed. See https://docs.mongodb.com/manual/core/read-isolation-consistency-recency/#causal-consistency"));
    }
    if after.is_some() && !matches!(effective_level, "majority" | "local" | "snapshot") {
        return Err(invalid("afterClusterTime field can be set only if level is equal to majority, local, or snapshot"));
    }
    if op_time.is_some() && effective_level == "snapshot" {
        return Err(invalid(
            "afterOpTime field cannot be set if level is equal to snapshot",
        ));
    }
    if at.is_some() && effective_level != "snapshot" {
        return Err(invalid(
            "atClusterTime field can be set only if level is equal to snapshot",
        ));
    }
    for (key, value) in [("atClusterTime", at), ("afterClusterTime", after)] {
        if value
            == Some(Timestamp {
                time: 0,
                increment: 0,
            })
        {
            return Err(invalid(format!("{key} cannot be a null timestamp")));
        }
    }
    let Some(name) = name else { return Ok(()) };
    let abort = name == "abortTransaction";
    let supported = if stage == Some("$changeStream") {
        level.is_none() || effective_level == "majority"
    } else if collection {
        name != "count" || effective_level != "snapshot"
    } else {
        effective_level == "local"
            || (abort && matches!(effective_level, "majority" | "snapshot"))
            || (name == "mapReduce" && effective_level == "available")
    };
    if !supported {
        let mut parsed = doc! {"level": effective_level};
        if let Some(value) = op_time {
            parsed.insert("afterOpTime", value);
        }
        if let Some(value) = after {
            parsed.insert("afterClusterTime", value);
        }
        if let Some(value) = at {
            parsed.insert("atClusterTime", value);
        }
        parsed.insert("provenance", provenance.unwrap_or("clientSupplied"));
        let mut message = format!("Command {name} does not support ").into_bytes();
        crate::bson_diagnostic::document(&mut message, &doc! {"readConcern": parsed})?;
        if let Some(stage) = stage {
            let required = if stage == "$changeStream" {
                "majority"
            } else {
                "local"
            };
            message.extend(format!(" :: caused by :: Aggregation stage {stage} cannot run with a readConcern other than '{required}'. Current readConcern: {effective_level}").as_bytes());
        } else {
            message.extend_from_slice(if abort {
                b" :: caused by :: only read concerns valid in transactions are supported"
            } else if collection {
                b" :: caused by :: read concern snapshot not supported"
            } else {
                b" :: caused by :: read concern not supported"
            });
        }
        return Err(Error::from_bytes(72, "InvalidOptions", message));
    }
    if crate::replica::active()
        && collection
        && (matches!(name, "find" | "aggregate" | "distinct" | "count")
            || (name == "getMore" && effective_level == "snapshot" && after.is_none()))
    {
        // The member dispatcher verifies causal bounds and pins any
        // requested historical view before command execution.
        return Ok(());
    }
    if (abort || collection) && effective_level == "snapshot" {
        return Err(Error::new(
            123,
            "NotAReplicaSet",
            "node needs to be a replica set member to use readConcern: snapshot",
        ));
    }
    if after.is_some() {
        if collection && name == "getMore" {
            return Err(invalid("afterClusterTime is not allowed for this command"));
        }
        return Err(Error::new(
            20,
            "IllegalOperation",
            "Cannot specify afterClusterTime readConcern without replication enabled",
        ));
    }
    if op_time.is_some() || (collection && effective_level == "linearizable") {
        return Err(Error::new(
            123,
            "NotAReplicaSet",
            "node needs to be a replica set member to use read concern",
        ));
    }
    Ok(())
}

use std::time::{Duration, Instant};

pub(crate) fn generic(command: &Document) -> Result<()> {
    if let Some(value) = command.get("$readPreference") {
        read_preference(value)?;
    }
    if let Some(value) = command.get("readConcern") {
        if !matches!(value, Bson::Null | Bson::Undefined | Bson::Document(_)) {
            return Err(wrong_type("request.readConcern", value, "object"));
        }
    }
    let mut database_envelope = Document::new();
    if let Some(value) = command.get("$db") {
        database_envelope.insert("$db", value.clone());
    }
    crate::command::validate_generic_fields(&database_envelope)?;
    Ok(())
}

pub(crate) fn deadline(command: &Document) -> Result<Option<Instant>> {
    Ok(if let Some(value) = command.get("maxTimeMS") {
        let count = crate::key::numeric_i64(value)?
            .ok_or_else(|| Error::bad_value("maxTimeMS must be a number"))?;
        if !(0..=i64::from(i32::MAX)).contains(&count) {
            return Err(Error::bad_value(format!(
                "{count} value for maxTimeMS is out of range [0, 2147483647]"
            )));
        }
        if matches!(value, Bson::Double(_)) && crate::key::numeric_integer(value)? != Some(count) {
            return Err(Error::bad_value("maxTimeMS has non-integral value"));
        }
        (count != 0).then(|| Instant::now() + Duration::from_millis(count as u64))
    } else {
        None
    })
}

pub(crate) fn check_deadline(deadline: Option<Instant>) -> Result<()> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(Error::new(
            50,
            "MaxTimeMSExpired",
            "operation exceeded time limit",
        ));
    }
    crate::session_cache::check_interrupt()
}
