//! Prepare client inserts before storage execution and transaction retries.
use crate::{
    codec,
    error::{Error, Result},
    key::validate_id,
    update_value::Clock,
    MAX_BSON_BYTES,
};
use bson::{doc, oid::ObjectId, Bson, Document};

// Default MongoDB 8.0 insert execution groups. Preparation stops at either
// boundary, or at an invalid document, before any documents in the group execute.
pub(crate) const GROUP_DOCUMENTS: usize = 500;
pub(crate) const GROUP_BYTES: usize = 256 * 1024;
pub(crate) const MAX_STORED_BYTES: usize = MAX_BSON_BYTES + 17;
const MAX_STORED_LEVELS: usize = 100;

pub(crate) struct Prepared {
    document: Document,
    generated_id: bool,
    pub bytes: usize,
}

impl Prepared {
    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn maximum_size(&self) -> usize {
        MAX_BSON_BYTES + if self.generated_id { 17 } else { 0 }
    }
}

pub(crate) fn validate_size_depth(document: &Document) -> Result<usize> {
    let bytes = codec::encode(document)?.len();
    if bytes > MAX_BSON_BYTES {
        return Err(Error::new(
            10334,
            "BSONObjectTooLarge",
            format!(
                "object to insert too large. size in bytes: {bytes}, max size: {MAX_BSON_BYTES}"
            ),
        ));
    }
    validate_storage_depth(document)?;
    Ok(bytes)
}

pub(crate) fn prepare(document: &Document, clock: &Clock, bypass: bool) -> Result<Prepared> {
    prepare_with(document, clock, bypass, crate::object_id::on_member)
}

pub(crate) fn prepare_with(
    document: &Document,
    clock: &Clock,
    bypass: bool,
    generate: fn() -> ObjectId,
) -> Result<Prepared> {
    let bytes = validate_size_depth(document)?;
    if let Some(id) = document.get("_id") {
        validate_id(id)?;
    }
    let id = document
        .get("_id")
        .cloned()
        .unwrap_or_else(|| Bson::ObjectId(generate()));
    let generated_id = !document.contains_key("_id");
    let bytes = bytes + if generated_id { 17 } else { 0 };
    let mut document_with_id = doc! { "_id": id };
    document_with_id.extend(document.clone());
    if !bypass {
        clock.replace_empty_timestamps(&mut document_with_id)?;
    }
    Ok(Prepared {
        document: document_with_id,
        generated_id,
        bytes,
    })
}

// The storage profile counts the document root once and includes empty
// containers. The wire decoder has its own bound for command envelopes.
pub(crate) fn validate_storage_depth(document: &Document) -> Result<()> {
    for value in document.values() {
        validate_depth(value, 1)?;
    }
    Ok(())
}

fn validate_depth(value: &Bson, parent_levels: usize) -> Result<()> {
    let children: &mut dyn Iterator<Item = &Bson> = match value {
        Bson::Document(document) => &mut document.values(),
        Bson::Array(values) => &mut values.iter(),
        Bson::JavaScriptCodeWithScope(code) => &mut code.scope.values(),
        Bson::RawLegacy(legacy) => match legacy.as_ref() {
            bson::RawLegacy::JavaScriptCodeWithScope { scope, .. } => &mut scope.values(),
            _ => return Ok(()),
        },
        _ => return Ok(()),
    };
    if parent_levels >= MAX_STORED_LEVELS {
        return Err(Error::new(
            15,
            "Overflow",
            format!("document exceeds {MAX_STORED_LEVELS} levels of nesting"),
        ));
    }
    for child in children {
        validate_depth(child, parent_levels + 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::Timestamp;

    #[test]
    fn preparation_checks_depth_and_identifiers_before_consuming_clock_ticks() {
        let zero = Bson::Timestamp(Timestamp {
            time: 0,
            increment: 0,
        });
        let clock = Clock::default();
        let mut nested = Bson::Int32(1);
        for _ in 0..100 {
            nested = Bson::Document(doc! { "x": nested });
        }
        assert_eq!(
            prepare(&doc! { "a": &zero, "nested": nested }, &clock, false)
                .err()
                .unwrap()
                .code,
            15
        );
        assert_eq!(
            prepare(&doc! { "a": &zero, "_id": [] }, &clock, false)
                .err()
                .unwrap()
                .code,
            53
        );
        assert!(clock.current().is_none());
        let mut nested = Bson::Document(Document::new());
        for _ in 0..98 {
            nested = Bson::Document(doc! { "x": nested });
        }
        let value = prepare(
            &doc! { "a": &zero, "nested": nested, "_id": &zero },
            &clock,
            true,
        )
        .unwrap();
        assert_eq!(value.document.get("a"), Some(&zero));
        assert_eq!(value.document.keys().next().unwrap(), "_id");
        assert_eq!(value.bytes, codec::encode(&value.document).unwrap().len());
        assert!(clock.current().is_none());
    }

    #[test]
    fn storage_depth_counts_empty_containers_and_scopes() {
        for leaf in [
            Bson::Document(Document::new()),
            Bson::Array(vec![]),
            Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                code: String::new(),
                scope: Document::new(),
            }),
        ] {
            let value = (0..98).fold(leaf, |value, _| Bson::Array(vec![value]));
            let allowed = doc! { "v": value };
            validate_storage_depth(&allowed).unwrap();
            let excessive = doc! { "v": allowed };
            assert_eq!(validate_storage_depth(&excessive).unwrap_err().code, 15);
        }
    }

    #[test]
    fn storage_depth_permits_trimming_legacy_data_and_no_op_updates() {
        use crate::{query::Query, update::Update};
        let deep = (0..100).fold(Bson::Int32(0), |value, _| Bson::Array(vec![value]));
        let old = doc! { "_id": 1, "v": deep, "n": 0 };
        let query = Query::parse(&doc! { "_id": 1 }).unwrap();
        let apply = |change| {
            Update::parse(&Bson::Document(change), false, &[])
                .unwrap()
                .apply(&old, &query, false, false, &Clock::default())
        };
        assert!(!apply(doc! { "$set": { "n": 0 } }).unwrap().modified);
        assert_eq!(apply(doc! { "$set": { "n": 1 } }).err().unwrap().code, 15);
        let trimmed = apply(doc! { "$unset": { "v": true } }).unwrap();
        assert_eq!(trimmed.document, doc! { "_id": 1, "n": 0 });
    }
}
