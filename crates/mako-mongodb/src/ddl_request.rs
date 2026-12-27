//! Envelope validation shared by collection and index lifecycle commands.
//! Concern extraction follows IDL fields and precedes execution constraints.
use crate::{
    command,
    error::{Error, Result},
};
use bson::{Bson, Document};

pub(crate) fn unknown(path: &str, key: impl AsRef<[u8]>) -> Error {
    let key = key.as_ref();
    let mut message = format!("BSON field '{path}").into_bytes();
    if !key.is_empty() {
        message.push(b'.');
        message.extend_from_slice(key);
    }
    message.extend_from_slice(b"' is an unknown field.");
    Error::from_bytes(40415, "IDLUnknownField", message)
}

pub(crate) fn field(name: &str, key: impl AsRef<[u8]>, allowed: &[&str]) -> Result<()> {
    let key = key.as_ref();
    command::validate_field_name(key, allowed).map_err(|error| {
        if error.code == 40415 {
            unknown(name, key)
        } else {
            error
        }
    })
}

pub(crate) fn fields(command: &Document, name: &str, allowed: &[&str]) -> Result<()> {
    for key in command.keys() {
        if key == "readConcern" && crate::read_metadata::write_time_bound(command, name).is_some() {
            continue;
        }
        field(name, key, allowed)?;
    }
    command::validate_generic_fields(command)
}

/// Read commands validate routing metadata before their command-specific fields.
pub(crate) fn read_fields(command: &Document, name: &str, allowed: &[&str]) -> Result<()> {
    for key in command.keys() {
        field(name, key, allowed)?;
    }
    command::validate_database_field(command)
}

pub(crate) fn missing(path: &str) -> Error {
    Error::new(
        40414,
        "IDLFailedToParse",
        format!("BSON field '{path}' is missing but a required field"),
    )
}

pub(crate) fn wrong_type(path: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "BSON field '{path}' is the wrong type '{}', expected type '{expected}'",
            command::bson_type_name(value)
        ),
    )
}

pub(crate) fn wrong_types(path: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "BSON field '{path}' is the wrong type '{}', expected types '[{expected}']",
            command::bson_type_name(value)
        ),
    )
}

pub(crate) fn collection<'a>(command: &'a Document, name: &str) -> Result<&'a str> {
    let value = command.get(name).unwrap_or(&Bson::Null);
    let collection = match value {
        Bson::String(name) | Bson::Symbol(name) => name.as_str(),
        value => {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "collection name has invalid type {}",
                    command::bson_type_name(value)
                ),
            ))
        }
    };
    let database = command.get_str("$db").map_err(|_| missing("$db"))?;
    if !valid_namespace((database, collection)) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!(
                "Invalid namespace specified: {}",
                namespace_text((database, collection))
            ),
        ));
    }
    Ok(collection)
}

fn namespace_parts(name: &str) -> (&str, &str) {
    name.split_once('.').unwrap_or((name, ""))
}

fn namespace_text((database, collection): (&str, &str)) -> String {
    if collection.is_empty() {
        database.to_owned()
    } else {
        format!("{database}.{collection}")
    }
}

fn valid_namespace((database, collection): (&str, &str)) -> bool {
    !database.is_empty()
        && database.len() <= 63
        && !database.chars().any(|c| " /\\.\"$\0".contains(c))
        && !collection.is_empty()
        && !collection.starts_with('.')
        && !collection.contains('\0')
}

pub(crate) fn drop_database_type(command: &Document) -> Result<()> {
    match command.get("dropDatabase") {
        None | Some(Bson::Null | Bson::Undefined) => Err(missing("dropDatabase.dropDatabase")),
        Some(Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)) => Ok(()),
        Some(value) => Err(wrong_types(
            "dropDatabase.dropDatabase",
            value,
            "long, decimal, double, int",
        )),
    }
}

pub(crate) struct Rename<'a> {
    pub source: (&'a str, &'a str),
    pub target: (&'a str, &'a str),
    pub drop_target: bool,
}

impl<'a> Rename<'a> {
    pub fn parse(command: &'a Document) -> Result<Self> {
        let mut target = None;
        let mut drop_target = false;
        for (key, value) in command {
            field(
                "renameCollection",
                key,
                &[
                    "renameCollection",
                    "to",
                    "dropTarget",
                    "writeConcern",
                    "maxTimeMS",
                ],
            )?;
            match key.as_str() {
                Some("to") => match value {
                    Bson::Null | Bson::Undefined => (),
                    Bson::String(name) => target = Some(name.as_str()),
                    value => return Err(wrong_type("renameCollection.to", value, "string")),
                },
                Some("dropTarget") => match value {
                    Bson::Boolean(flag) => drop_target = *flag,
                    Bson::Binary(_) => {
                        return Err(Error::unsupported(
                            "rename target UUID matching is not implemented",
                        ))
                    }
                    value => return Err(wrong_types("renameCollection.dropTarget", value, "")),
                },
                _ => (),
            }
        }
        command::validate_generic_fields(command)?;
        let target = target.ok_or_else(|| missing("renameCollection.to"))?;
        let source = match command.get("renameCollection") {
            None | Some(Bson::Null | Bson::Undefined) => {
                return Err(missing("renameCollection.renameCollection"))
            }
            Some(Bson::String(name)) => name.as_str(),
            Some(value) => {
                return Err(wrong_type(
                    "renameCollection.renameCollection",
                    value,
                    "string",
                ))
            }
        };
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        crate::write_concern::parse(command)?;
        let source = namespace_parts(source);
        let target = namespace_parts(target);
        if source == target {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "Can't rename a collection to itself",
            ));
        }
        for (side, namespace) in [("source", source), ("target", target)] {
            if !valid_namespace(namespace) {
                return Err(Error::new(
                    73,
                    "InvalidNamespace",
                    format!("Invalid {side} namespace: {}", namespace_text(namespace)),
                ));
            }
        }
        Ok(Self {
            source,
            target,
            drop_target,
        })
    }
}
