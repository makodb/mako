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
    for value in document.values() {
        validate_depth(value, 1)?;
    }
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

fn validate_depth(value: &Bson, depth: usize) -> Result<()> {
    let children: &mut dyn Iterator<Item = &Bson> = match value {
        Bson::Document(document) if !document.is_empty() => &mut document.values(),
        Bson::Array(values) if !values.is_empty() => &mut values.iter(),
        _ => return Ok(()),
    };
    // The default storage limit is the BSON limit (200) minus 20 system levels.
    // An empty object or array does not add a level.
    if depth >= 180 {
        return Err(Error::new(
            15,
            "Overflow",
            "document exceeds 180 levels of nesting",
        ));
    }
    for child in children {
        validate_depth(child, depth + 1)?;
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
        for _ in 0..180 {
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
        for _ in 0..179 {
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
}
