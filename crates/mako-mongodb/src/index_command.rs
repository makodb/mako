//! Requests for ordered index construction. Specialized index options remain
//! rejected until their storage and execution semantics are available.
use crate::{
    command,
    error::{Error, Result},
};
use bson::{Bson, Document};

pub(crate) struct Create {
    pub collection: String,
    pub specs: Vec<Document>,
}

pub(crate) enum Selection {
    Name(String),
    Names(Vec<String>),
    Key(Document),
}

pub(crate) struct Drop {
    pub collection: String,
    pub selection: Selection,
}

impl Drop {
    pub fn parse(command: &Document) -> Result<Self> {
        crate::index_catalog::validate_read_concern_type(command)?;
        let mut selection = None;
        for (field, value) in command {
            command::validate_field_name(
                field,
                &[
                    "dropIndexes",
                    "index",
                    "writeConcern",
                    "readConcern",
                    "maxTimeMS",
                ],
            )?;
            if field == "index" {
                selection = Some(match value {
                    Bson::String(name) => Selection::Name(name.clone()),
                    Bson::Document(key) => Selection::Key(key.clone()),
                    Bson::Array(names) => Selection::Names(
                        names
                            .iter()
                            .map(|name| {
                                name.as_str().map(str::to_owned).ok_or_else(|| {
                                    Error::new(14, "TypeMismatch", "index names must be strings")
                                })
                            })
                            .collect::<Result<_>>()?,
                    ),
                    _ => {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            "index must be a name, key pattern or array of names",
                        ))
                    }
                });
            }
        }
        command::validate_generic_fields(command)?;
        let selection =
            selection.ok_or_else(|| Error::new(40414, "IDLFailedToParse", "missing index"))?;
        let collection = match command.get("dropIndexes") {
            Some(Bson::String(name) | Bson::Symbol(name)) => name.clone(),
            _ => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "dropIndexes requires a collection name",
                ))
            }
        };
        no_deadline(command)?;
        crate::index_catalog::local_read_concern(command, "dropIndexes")?;
        crate::document::write_concern(command)?;
        Ok(Self {
            collection,
            selection,
        })
    }
}

fn no_deadline(command: &Document) -> Result<()> {
    if let Some(value) = command.get("maxTimeMS") {
        let count = crate::key::numeric_i64(value)
            .ok()
            .flatten()
            .filter(|value| *value >= 0)
            .ok_or_else(|| Error::bad_value("maxTimeMS must be a nonnegative integer"))?;
        if crate::compare::compare(value, &Bson::Int64(count))? != std::cmp::Ordering::Equal {
            return Err(Error::bad_value("maxTimeMS must be an integer"));
        }
        if count != 0 {
            return Err(Error::unsupported("command deadlines are not implemented"));
        }
    }
    Ok(())
}

impl Create {
    pub fn parse(command: &Document) -> Result<Self> {
        crate::index_catalog::validate_read_concern_type(command)?;
        let mut indexes = None;
        for (field, value) in command {
            command::validate_field_name(
                field,
                &[
                    "createIndexes",
                    "indexes",
                    "writeConcern",
                    "readConcern",
                    "commitQuorum",
                    "maxTimeMS",
                    "ignoreUnknownIndexOptions",
                ],
            )?;
            match (field.as_str(), value) {
                ("indexes", Bson::Null | Bson::Undefined) => (),
                ("indexes", Bson::Array(values)) => {
                    let mut specs = Vec::new();
                    for value in values {
                        let spec = value.as_document().ok_or_else(|| {
                            Error::new(14, "TypeMismatch", "index specification must be an object")
                        })?;
                        specs.push(spec);
                    }
                    indexes = Some(specs);
                }
                ("indexes", _) => {
                    return Err(Error::new(14, "TypeMismatch", "indexes must be an array"))
                }
                (
                    "commitQuorum",
                    Bson::Null
                    | Bson::Undefined
                    | Bson::String(_)
                    | Bson::Int32(_)
                    | Bson::Int64(_)
                    | Bson::Double(_)
                    | Bson::Decimal128(_),
                ) => (),
                ("commitQuorum", _) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        "commitQuorum must be numeric or a string",
                    ))
                }
                (
                    "ignoreUnknownIndexOptions",
                    Bson::Boolean(false) | Bson::Null | Bson::Undefined,
                ) => (),
                ("ignoreUnknownIndexOptions", Bson::Boolean(true)) => {
                    return Err(Error::unsupported(
                        "ignoring index specification options is not implemented",
                    ))
                }
                ("ignoreUnknownIndexOptions", _) => {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        "ignoreUnknownIndexOptions must be a boolean",
                    ))
                }
                _ => (),
            }
        }
        command::validate_generic_fields(command)?;
        let indexes =
            indexes.ok_or_else(|| Error::new(40414, "IDLFailedToParse", "missing indexes"))?;
        if indexes.is_empty() {
            return Err(Error::bad_value("must specify at least one index"));
        }
        let collection = match command.get("createIndexes") {
            Some(Bson::String(name) | Bson::Symbol(name)) => name.clone(),
            _ => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "createIndexes requires a collection name",
                ))
            }
        };
        no_deadline(command)?;
        crate::index_catalog::local_read_concern(command, "createIndexes")?;
        crate::document::write_concern(command)?;
        if command
            .get("commitQuorum")
            .is_some_and(|value| !matches!(value, Bson::Null | Bson::Undefined))
        {
            return Err(Error::bad_value(
                "standalone servers cannot specify commitQuorum",
            ));
        }
        let mut specs = Vec::new();
        for spec in indexes {
            if command.get_bool("apiStrict") == Ok(true)
                && ["background", "bucketSize", "sparse", "storageEngine"]
                    .iter()
                    .any(|field| spec.contains_key(field))
            {
                return Err(Error::new(
                    323,
                    "APIStrictError",
                    "index option is not in API Version 1",
                ));
            }
            specs.push(crate::index_spec::normalize(spec)?);
        }
        Ok(Self { collection, specs })
    }
}
