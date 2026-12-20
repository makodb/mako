//! Requests for ordered index construction. Specialized index options remain
//! rejected until their storage and execution semantics are available.
use crate::{
    command,
    ddl_request::{collection, field as validate_field, missing, wrong_type, wrong_types},
    error::{Error, Result},
};
use bson::{Bson, Document};

pub(crate) struct Create {
    pub collection: String,
    pub specs: Vec<Document>,
    pub strict: bool,
    pub quorum: Option<Bson>,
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
            validate_field(
                "dropIndexes",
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
                                    wrong_types("dropIndexes.index", value, "string")
                                })
                            })
                            .collect::<Result<_>>()?,
                    ),
                    _ => return Err(wrong_types("dropIndexes.index", value, "string")),
                });
            }
        }
        command::validate_generic_fields(command)?;
        let selection = selection.ok_or_else(|| missing("dropIndexes.index"))?;
        let collection = collection(command, "dropIndexes")?.to_owned();
        crate::session::validate(command)?;
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        crate::index_catalog::local_read_concern(command, "dropIndexes")?;
        crate::write_concern::parse(command)?;
        Ok(Self {
            collection,
            selection,
        })
    }
}

impl Create {
    pub fn parse(command: &Document) -> Result<Self> {
        crate::index_catalog::validate_read_concern_type(command)?;
        let mut indexes = None;
        let mut quorum = None;
        for (field, value) in command {
            validate_field(
                "createIndexes",
                field,
                &[
                    "createIndexes",
                    "indexes",
                    "writeConcern",
                    "readConcern",
                    "commitQuorum",
                    "maxTimeMS",
                    "ignoreUnknownIndexOptions",
                    "help",
                ],
            )?;
            match (field.as_str(), value) {
                (Some("indexes"), Bson::Null | Bson::Undefined) => (),
                (Some("indexes"), Bson::Array(values)) => {
                    let mut specs = Vec::new();
                    for value in values {
                        if matches!(value, Bson::Null | Bson::Undefined) {
                            continue;
                        }
                        let spec = value
                            .as_document()
                            .ok_or_else(|| wrong_type("createIndexes.indexes", value, "object"))?;
                        specs.push(spec);
                    }
                    indexes = Some(specs);
                }
                (Some("indexes"), _) => {
                    return Err(wrong_type("createIndexes.indexes", value, "array"))
                }
                (Some("commitQuorum"), Bson::Null | Bson::Undefined) => (),
                (Some("commitQuorum"), value) => {
                    use crate::commit_quorum::Quorum;
                    let parsed = Quorum::parse(value, true)?;
                    parsed.validate()?;
                    quorum = Some(match parsed {
                        Quorum::Mode(_) => value.clone(),
                        Quorum::Members(n) => Bson::Int32(n as i32),
                    });
                }
                (
                    Some("ignoreUnknownIndexOptions"),
                    Bson::Boolean(false) | Bson::Null | Bson::Undefined,
                ) => (),
                (Some("ignoreUnknownIndexOptions"), Bson::Boolean(true)) => {
                    return Err(Error::unsupported(
                        "ignoring index specification options is not implemented",
                    ))
                }
                (Some("ignoreUnknownIndexOptions"), _) => {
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
        let indexes = indexes.ok_or_else(|| missing("createIndexes.indexes"))?;
        let collection = collection(command, "createIndexes")?.to_owned();
        crate::session::validate(command)?;
        if command.contains_key("help") {
            return Err(Error::unsupported("createIndexes help is not implemented"));
        }
        crate::operation::set_deadline(crate::read_metadata::deadline(command)?);
        crate::index_catalog::local_read_concern(command, "createIndexes")?;
        crate::write_concern::parse(command)?;
        // Mongos creates the database before the member rejects an empty
        // index list. Preserve the standalone validation order.
        if indexes.is_empty() && !crate::router::active() {
            return Err(Error::bad_value(
                "Must specify at least one index to create",
            ));
        }
        if quorum.is_some() && !crate::replica::active() {
            return Err(Error::bad_value("Standalones can't specify commitQuorum"));
        }
        Ok(Self {
            quorum,
            collection,
            specs: indexes.into_iter().cloned().collect(),
            strict: command.get_bool("apiStrict") == Ok(true),
        })
    }

    pub(crate) fn ordinary(&self) -> Result<Vec<crate::index_spec::CommandSpec>> {
        let mut specs = Vec::new();
        for spec in &self.specs {
            specs.push(crate::index_spec::CommandSpec::parse(spec)?);
            if self.strict && crate::text_search::catalog::is_text(spec) {
                return Err(crate::index_spec::specification_context(
                    spec,
                    Error::new(
                        323,
                        "APIStrictError",
                        "text indexes cannot be created with apiStrict: true",
                    ),
                ));
            }
        }
        Ok(specs)
    }
}
