//! A clustered index is declared by create. createIndexes can recognize an
//! existing one, but cannot materialize a new one or change its definition.
use super::*;
use crate::bson_diagnostic::{document, value as describe};

pub(super) fn field(input: &Document, value: &Bson) -> Result<()> {
    let Ok(enabled) = flag(value, "clustered") else {
        let mut message = b"The field 'clustered has value clustered: ".to_vec();
        describe(&mut message, value)?;
        message.extend_from_slice(b", which is not convertible to bool");
        return Err(specification_context(
            input,
            Error::from_bytes(14, "TypeMismatch", message),
        ));
    };
    if !enabled {
        return Err(specification_context(
            input,
            Error::new(
                6492800,
                "Location6492800",
                "Value 'false' for field 'clustered' is invalid",
            ),
        ));
    }
    Ok(())
}

pub(super) fn fields(input: &Document) -> Result<()> {
    if input.get_bool("unique") != Ok(true) {
        return Err(cannot_create(
            "The 'unique' field is required when 'clustered' is specified",
        ));
    }
    for name in input.keys() {
        if !matches!(
            name.as_str(),
            Some("key" | "name" | "v" | "unique" | "clustered" | "expireAfterSeconds")
        ) {
            let mut message = format!("The field '{name}' is not valid for a clustered index specification. Specification: ").into_bytes();
            document(&mut message, input)?;
            return Err(specification_context(
                input,
                Error::from_bytes(197, "InvalidIndexSpecificationOption", message),
            ));
        }
    }
    Ok(())
}

impl CommandSpec {
    pub(crate) fn check_clustered(
        &self,
        normalized: &Document,
        collection: Option<&crate::catalog::Collection>,
    ) -> Result<()> {
        let explicit = self.original.contains_key("clustered");
        let registered =
            collection.and_then(|metadata| metadata.options.get_document("clusteredIndex").ok());
        if registered.is_none() && !explicit {
            return Ok(());
        }
        if collection.is_none() {
            return Err(Error::new(
                6100900,
                "Location6100900",
                "Cannot implicitly create a new collection with createIndex 'clustered' option",
            ));
        }
        let mut requested = self.original.clone();
        requested.remove("collation");
        for key in ["v", "collation"] {
            if let Some(value) = normalized.get(key) {
                requested.insert(key, value.clone());
            }
        }
        if explicit {
            fields(&requested)?;
        }
        if let Some(clustered) = registered {
            if normalized.get_str("name") == Ok("_id_") {
                if normalized.get("v") != clustered.get("v") {
                    return Err(specification_context(&requested, Error::new(6100908,"Location6100908",
                        "Cannot create an index with the same key pattern as the collection's clusteredIndex but a different 'v' field")));
                }
                return Ok(());
            }
            if normalized.get("name") == clustered.get("name") {
                let mut message = b"Cannot create an index where the name matches the clusteredIndex but the key does not - indexSpec: ".to_vec();
                document(&mut message, &requested)?;
                message.extend_from_slice(b", clusteredIndex: ");
                document(&mut message, clustered)?;
                return Err(specification_context(
                    &requested,
                    Error::from_bytes(6100906, "Location6100906", message),
                ));
            }
        }
        if explicit {
            return Err(specification_context(&requested, Error::new(6243700,
                "Location6243700", "Cannot create index with option 'clustered' that does not match an existing clustered index")));
        }
        Ok(())
    }
}
