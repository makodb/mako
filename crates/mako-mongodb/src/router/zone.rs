//! Legacy zone commands parse required fields after help and the command
//! envelope. A literal null removes an assignment with the same bounds.
use super::*;
use crate::compare::compare_documents;
use collection::format_key;

pub(crate) enum Change<'a> {
    Membership {
        shard: &'a str,
        zone: &'a str,
        add: bool,
    },
    Range {
        ns: &'a str,
        min: &'a Document,
        max: &'a Document,
        zone: Option<&'a str>,
    },
}

fn missing_field(name: &str) -> Error {
    Error::new(4, "NoSuchKey", format!("Missing expected field \"{name}\""))
}

fn bad_type(name: &str, kind: &str, v: &Bson) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "\"{name}\" had the wrong type. Expected {kind}, found {}",
            crate::command::bson_type_name(v)
        ),
    )
}

fn text_field<'a>(cmd: &'a Document, name: &str) -> Result<&'a str> {
    let v = cmd.get(name).ok_or_else(|| missing_field(name))?;
    v.as_str().ok_or_else(|| bad_type(name, "string", v))
}

fn endpoint<'a>(cmd: &'a Document, name: &str) -> Result<&'a Document> {
    let point = cmd
        .get(name)
        .ok_or_else(|| missing_field(name))
        .and_then(|v| v.as_document().ok_or_else(|| bad_type(name, "object", v)))
        .map_err(|e| e.with_context(&format!("The field '{name}' cannot be parsed")))?;
    if point.is_empty() {
        return Err(Error::bad_value(format!(
            "The field '{name}' cannot be empty"
        )));
    }
    Ok(point)
}

impl<'a> Change<'a> {
    pub fn parse(name: &str, cmd: &'a Document) -> Result<Self> {
        let target = text_field(cmd, name)?;
        if name != "updateZoneKeyRange" {
            return Ok(Self::Membership {
                shard: target,
                zone: text_field(cmd, "zone")?,
                add: name == "addShardToZone",
            });
        }
        if target.split_once('.').is_none_or(|(db, c)| {
            db.is_empty() || c.is_empty() || c.starts_with('.') || target.contains('\0')
        }) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("{target} is not a valid namespace"),
            ));
        }
        let min = endpoint(cmd, "min")?;
        let max = endpoint(cmd, "max")?;
        let _binary = crate::collation::Collation::default().enter();
        if !compare_documents(min, max)?.is_lt() {
            return Err(Error::new(
                9,
                "FailedToParse",
                format!(
                    "min: {} should be less than max: {}",
                    format_key(min)?,
                    format_key(max)?
                ),
            ));
        }
        let zone = match cmd.get("zone") {
            Some(Bson::Null) => None,
            Some(Bson::String(zone)) => Some(zone.as_str()),
            Some(v) => return Err(bad_type("zone", "string or null", v)),
            None => return Err(missing_field("zone")),
        };
        Ok(Self::Range {
            ns: target,
            min,
            max,
            zone,
        })
    }
}
