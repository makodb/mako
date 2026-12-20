//! Parse write concern before execution. Members can report a concern that
//! cannot be satisfied after the local commit, including on a retry.
use crate::{
    command::bson_type_name,
    error::{Error, Result},
    request_fields::{Field, Fields},
};
use bson::{Bson, Document};

pub(crate) struct Concern {
    pub acknowledged: bool,
}

pub(crate) fn safe_bool(path: &str, value: &Bson, types: &str) -> Result<Option<bool>> {
    Ok(match value {
        Bson::Null | Bson::Undefined => None,
        Bson::Boolean(value) => Some(*value),
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            Some(crate::compare::compare(value, &Bson::Int32(0))? != std::cmp::Ordering::Equal)
        }
        value => {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "BSON field '{path}' is the wrong type '{}', expected types '[{types}']",
                    bson_type_name(value)
                ),
            ))
        }
    })
}

pub(crate) fn parse(command: &Document) -> Result<Concern> {
    let Some(value) = command.get("writeConcern") else {
        return Ok(Concern { acknowledged: true });
    };
    let document = value.as_document().ok_or_else(|| {
        Error::new(
            14,
            "TypeMismatch",
            format!(
                "\"writeConcern\" had the wrong type. Expected object, found {}",
                bson_type_name(value)
            ),
        )
    })?;
    parse_ordered(&Fields::borrowed(document), !crate::replica::active(), None)
}

pub(crate) fn parse_field(field: &Field<'_>) -> Result<Concern> {
    if !matches!(*field.value, Bson::Document(_)) {
        let mut command = Document::new();
        command.insert("writeConcern", field.value.as_ref().clone());
        return parse(&command);
    }
    parse_ordered(
        &field.document("writeConcern")?,
        !crate::replica::active(),
        None,
    )
}

/// A proposed default can name a replication mode even when the receiving
/// server cannot apply that mode to a local write.
pub(crate) fn default_concern(document: &Fields<'_>) -> Result<()> {
    parse_ordered(document, false, None).map(|_| ())
}

pub(crate) fn effective(document: &Document) -> Result<Document> {
    let mut normalized = Document::new();
    parse_ordered(&Fields::borrowed(document), false, Some(&mut normalized))?;
    Ok(normalized)
}

fn parse_ordered(
    document: &Fields<'_>,
    local: bool,
    normalized: Option<&mut Document>,
) -> Result<Concern> {
    let mut count = 1;
    let mut mode = None;
    let mut journal = false;
    let mut has_journal = false;
    let mut fsync = false;
    let mut tagged = None;
    let mut timeout = 0;
    let mut provenance = "clientSupplied";
    let mut seen = std::collections::HashSet::new();
    for element in &document.0 {
        let (field, value) = (&element.name, element.value.as_ref());
        if element.is_null()
            && matches!(
                field.as_str(),
                Some("j") | Some("fsync") | Some("provenance")
            )
        {
            continue;
        }
        match field.as_str() {
            Some("j") | Some("fsync") => {
                safe_bool(
                    &format!("WriteConcernOptions.{field}"),
                    value,
                    "long, decimal, int, double, bool",
                )?;
            }
            Some("provenance") if value.as_string_bytes().is_none() => {
                return Err(crate::ddl_request::wrong_type(
                    "WriteConcernOptions.provenance",
                    value,
                    "string",
                ))
            }
            _ => (),
        }
        element.check_duplicate(&mut seen, "WriteConcernOptions")?;
        match field.as_str() {
            Some("w") => match value {
                Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
                    if crate::compare::is_nan(value) {
                        return Err(Error::new(9, "FailedToParse", "w cannot be NaN"));
                    }
                    count = crate::key::numeric_i64(value)?.expect("numeric BSON");
                    if !(0..=50).contains(&count) {
                        return Err(Error::new(9, "FailedToParse", format!(
                            "w has to be a non-negative number and not greater than 50; found: {count}"
                        )));
                    }
                }
                Bson::String(_) | Bson::RawString(_) => {
                    let name = value.as_string_bytes().expect("string BSON");
                    mode = Some(name);
                }
                Bson::Null | Bson::Undefined => mode = Some(b""),
                Bson::Document(tags) => {
                    if tags.is_empty() {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            "tagged write concern requires tags",
                        ));
                    }
                    for (name, value) in tags {
                        if crate::key::numeric_i32(value)?.is_none() {
                            let mut message = format!(
                                "tags must be a single level document with only number values; found: {name}: "
                            ).into_bytes();
                            crate::bson_diagnostic::value(&mut message, value)?;
                            return Err(Error::from_bytes(9, "FailedToParse", message));
                        }
                    }
                    tagged = Some(tags);
                }
                value => {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        format!(
                            "w has to be a number, string, or object; found: {}",
                            bson_type_name(value)
                        ),
                    ))
                }
            },
            Some("j") | Some("fsync") => {
                let flag = safe_bool(
                    &format!("WriteConcernOptions.{field}"),
                    value,
                    "long, decimal, int, double, bool",
                )?
                .unwrap_or(false);
                if field == "j" {
                    has_journal = true;
                    journal = flag;
                } else {
                    fsync = flag;
                }
            }
            Some("wtimeout") => {
                // The custom parser accepts other BSON types as zero, rounds
                // Decimal128 and truncates doubles through safeNumberLong.
                timeout = crate::key::numeric_i64(value)?.unwrap_or(0);
                if timeout > i64::from(i32::MAX) {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        "wtimeout must be a 32-bit integer",
                    ));
                }
            }
            Some("wElectionId") | Some("wOpTime") | Some("getLastError") => (),
            Some("provenance") => {
                if matches!(value, Bson::Null | Bson::Undefined) {
                    continue;
                }
                let source = value.as_string_bytes().ok_or_else(|| Error::new(
                    14,
                    "TypeMismatch",
                    format!("BSON field 'WriteConcernOptions.provenance' is the wrong type '{}', expected type 'string'", bson_type_name(value)),
                ))?;
                if !matches!(
                    source,
                    b"clientSupplied"
                        | b"implicitDefault"
                        | b"customDefault"
                        | b"getLastErrorDefaults"
                        | b"internalWriteDefault"
                ) {
                    let mut message = b"Enumeration value '".to_vec();
                    message.extend_from_slice(source);
                    message.extend_from_slice(
                        b"' for field 'WriteConcernOptions.provenance' is not a valid value.",
                    );
                    return Err(Error::from_bytes(2, "BadValue", message));
                }
                provenance = std::str::from_utf8(source).expect("validated concern provenance");
            }
            _ => {
                return Err(Error::new(
                    40415,
                    "IDLUnknownField",
                    format!("BSON field 'WriteConcernOptions.{field}' is an unknown field."),
                ))
            }
        }
    }
    if journal && fsync {
        return Err(Error::new(
            9,
            "FailedToParse",
            "fsync and j options cannot be used together",
        ));
    }
    if let Some(name) = mode.filter(|name| name.contains(&0)) {
        let mut message = b"illegal embedded NUL byte in write concern ".to_vec();
        message.extend_from_slice(name);
        return Err(Error::from_bytes(103742, "Location103742", message));
    }
    if local && count > 1 {
        return Err(Error::bad_value(
            "cannot use 'w' > 1 when a host is not replicated",
        ));
    }
    if let Some(mode) = mode.filter(|name| local && *name != b"majority") {
        let mut message = b"cannot use non-majority 'w' mode \"".to_vec();
        message.extend_from_slice(mode);
        message.extend_from_slice(b"\" when a host is not a member of a replica set");
        return Err(Error::from_bytes(2, "BadValue", message));
    }
    if let Some(report) = normalized {
        let w = if let Some(tags) = tagged {
            let mut values = Document::new();
            for (name, value) in tags {
                values.insert(
                    name.clone(),
                    crate::key::numeric_i32(value)?.expect("numeric tag count"),
                );
            }
            Bson::Document(values)
        } else if let Some(name) = mode {
            Bson::from_string_bytes(name.to_vec())
        } else {
            Bson::Int32(count as i32)
        };
        report.insert("w", w);
        if has_journal && !fsync {
            report.insert("j", journal);
        }
        report.insert("wtimeout", timeout as i32);
        if fsync {
            report.insert("fsync", true);
        }
        report.insert("provenance", provenance);
    }
    Ok(Concern {
        acknowledged: count != 0 || journal || fsync,
    })
}
