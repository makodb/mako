//! Commands registered even when their backing features are disabled.
//! Parse the actual request before checking the deployment requirements.
use super::Command;
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_metadata, write_concern,
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "analyze"
            | "getChangeStreamState"
            | "setChangeStreamState"
            | "listDatabasesForAllTenants"
            | "setProfilingFilterGlobally"
    )
}

pub(super) fn execute(
    entry: &Command,
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
) -> Result<Document> {
    let name = entry.name;
    let request = match name {
        // This internal listing accepts API parameters without enforcing v1.
        "listDatabasesForAllTenants" => Request::internal(command, raw, name)?,
        "setProfilingFilterGlobally" => Request::legacy(command, raw, name, sequences)?,
        _ => Request::parse(command, raw, name, false)?,
    };
    if name == "setProfilingFilterGlobally" {
        if let Some(target) = request.fields.0[0].value.as_string_bytes() {
            super::legacy_name(target)?;
        }
        crate::router::metadata::validate_fields(&request, name, false)?;
    } else {
        options(&request, name)?;
        if name == "analyze" {
            request.collection()?;
        }
    }
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: {name} {}",entry.help),"ok":1.0});
    }
    if crate::router::active() && name == "setProfilingFilterGlobally" {
        write_concern::parse(command)?;
    }
    crate::operation::set_deadline(request.check_options(entry.admin, name == "analyze")?);
    if crate::router::active() && request.metadata.database == b"local" {
        return Err(crate::router::local_error());
    }
    Err(match name {
        "analyze" => {
            let (code, label) = if crate::router::active() {
                (6765500, "Location6765500")
            } else {
                (6660400, "Location6660400")
            };
            Error::new(
                code,
                label,
                "Analyze command requires common query framework feature flag to be enabled",
            )
        }
        "setProfilingFilterGlobally" => Error::new(
            7283301,
            "Location7283301",
            "setProfilingFilterGlobally command requires query knob to be enabled",
        ),
        "listDatabasesForAllTenants" => Error::new(
            115,
            "CommandNotSupported",
            "Multitenancy not enabled, command not supported",
        ),
        _ => Error::new(
            115,
            "CommandNotSupported",
            format!("{name} command is only supported in serverless"),
        ),
    })
}

fn options(request: &Request<'_>, name: &str) -> Result<()> {
    let mut seen = HashSet::new();
    let mut enabled = false;
    for field in request.fields.0.iter().skip(1) {
        let key = field.name.as_str();
        if key.is_some_and(|k| request_metadata::FIELDS.contains(&k)) {
            continue;
        }
        let path = format!("{name}.{}", field.name);
        let value = field.value.as_ref();
        match (name, key) {
            ("analyze", Some("key")) => {
                if field.is_null() {
                    continue;
                }
                if !matches!(value, Bson::String(_)) {
                    return Err(wrong_type(&path, value, "string"));
                }
            }
            ("analyze", Some(key @ ("sampleSize" | "numberBuckets" | "sampleRate"))) => {
                if field.is_null() {
                    continue;
                }
                sample(key, &path, value)?;
            }
            ("setChangeStreamState", Some("enabled")) => {
                if field.is_null() {
                    continue;
                }
                if !matches!(value, Bson::Boolean(_)) {
                    return Err(wrong_type(&path, value, "bool"));
                }
                enabled = true;
            }
            ("listDatabasesForAllTenants", Some("filter")) => {
                if field.is_null() {
                    continue;
                }
                if !matches!(value, Bson::Document(_)) {
                    return Err(wrong_type(&path, value, "object"));
                }
            }
            ("listDatabasesForAllTenants", Some("nameOnly")) => {
                if field.is_null() {
                    continue;
                }
                write_concern::safe_bool(&path, value, "decimal, bool, double, int, long")?;
            }
            ("listDatabasesForAllTenants", _) => (),
            _ => return Err(unknown(name, &field.name)),
        }
        field.check_duplicate(&mut seen, name)?;
    }
    if name == "setChangeStreamState" && !enabled {
        return Err(missing("setChangeStreamState.enabled"));
    }
    Ok(())
}

fn sample(key: &str, path: &str, value: &Bson) -> Result<()> {
    let numeric = || wrong_types(path, value, "long, decimal, double, int");
    let invalid = |relation: &str, actual: String| {
        Error::bad_value(format!(
            "BSON field '{key}' value must be {relation}, actual value '{actual}'"
        ))
    };
    if key == "sampleRate" {
        let n = crate::arithmetic::as_double(value).ok_or_else(numeric)?;
        // Match the IDL safe conversion. Decimal128 is clamped against the
        // smallest positive normal double. Doubles keep their sign and infinities.
        const EXACT: f64 = (1_i64 << 53) as f64;
        let n = match value {
            _ if n.is_nan() => 0.0,
            Bson::Int64(_) => n.clamp(-EXACT, EXACT),
            Bson::Decimal128(_) => n.clamp(f64::MIN_POSITIVE, f64::MAX),
            _ => n,
        };
        if n <= 0.0 || n > 1.0 {
            return Err(invalid(
                if n <= 0.0 { "> 0" } else { "<= 1" },
                crate::bson_diagnostic::stream_double(n),
            ));
        }
    } else {
        let n = crate::key::numeric_i32(value)?.ok_or_else(numeric)?;
        if n <= 0 {
            return Err(invalid("> 0", n.to_string()));
        }
    }
    Ok(())
}
