//! Storage declarations are catalog metadata. They are never passed to the native store.
use crate::{
    ddl_request::{unknown, wrong_type},
    error::{Error, Result},
    index_modify::invalid,
};
use bson::{Bson, Document};

fn engine(doc: &Document, legacy_series: bool) -> Result<()> {
    for (key, value) in doc {
        let options = value.as_document().ok_or_else(|| {
            Error::bad_value(format!(
                "'storageEngine.{key}' has to be an embedded document."
            ))
        })?;
        if key != "wiredTiger" {
            return Err(invalid(format!(
                "{key} is not a registered storage engine for this server"
            )));
        }
        for (key, value) in options {
            if key != "configString" {
                return Err(invalid(format!("'{key}' is not a supported option.")));
            }
            let setting = value.as_str().ok_or_else(|| {
                Error::new(14, "TypeMismatch", "'configString' must be a string.")
            })?;
            // Preserve existing bucket metadata. Ordinary collections and
            // indexes accept only the declaration covered by engine.create.
            if !legacy_series && !matches!(setting, "" | "block_compressor=zlib") {
                return Err(Error::unsupported("unsupported WiredTiger configuration"));
            }
        }
    }
    Ok(())
}

pub(crate) fn collection(
    field: &str,
    value: &Bson,
    metadata: &mut Document,
    series: bool,
) -> Result<()> {
    let path = format!("create.{field}");
    let data = value
        .as_document()
        .ok_or_else(|| wrong_type(&path, value, "object"))?;
    if field == "indexOptionDefaults" {
        for (key, value) in data {
            if key != "storageEngine" {
                return Err(unknown(&path, key));
            }
            engine(
                value.as_document().ok_or_else(|| {
                    wrong_type("create.indexOptionDefaults.storageEngine", value, "object")
                })?,
                series,
            )?;
        }
    } else {
        engine(data, series)?;
    }
    if !data.is_empty() {
        metadata.insert(field, data);
    }
    Ok(())
}

pub(crate) fn index(value: &Bson) -> Result<()> {
    let doc = value
        .as_document()
        .ok_or_else(|| wrong_type("storageEngine", value, "object"))?;
    engine(doc, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn engine_declaration_roundtrips_secondary_and_rejects_malformed_options() {
        let declaration = doc! {"wiredTiger":{"configString":"block_compressor=zlib"}};
        let input = doc! {"name":"hello_1","key":{"hello":1},"storageEngine":declaration.clone()};
        let spec = crate::index_spec::normalize_command(&input).unwrap();
        let listed = crate::index_spec::information(&spec);
        assert_eq!(listed.get_document("storageEngine"), Ok(&declaration));
        assert_eq!(crate::index_spec::normalize(&listed).unwrap(), spec);
        for invalid in [
            doc! {"wiredTiger":"wrong"},
            doc! {"wiredTiger":{"configString":1}},
            doc! {"wiredTiger":{"configString":"unknown=1"}},
        ] {
            let mut changed = input.clone();
            changed.insert("storageEngine", invalid.clone());
            assert!(crate::index_spec::normalize_command(&changed).is_err());
            let mut options = Document::new();
            let defaults = Bson::Document(doc! {"storageEngine":invalid});
            assert!(collection("indexOptionDefaults", &defaults, &mut options, false).is_err());
            assert!(options.is_empty());
        }
    }

    #[test]
    fn engine_declaration_preserves_older_time_series_metadata() {
        let original =
            Bson::Document(doc! {"wiredTiger":{"configString":"block_compressor=snappy"}});
        let mut options = Document::new();
        collection("storageEngine", &original, &mut options, true).unwrap();
        assert_eq!(options.get("storageEngine"), Some(&original));
    }
}
