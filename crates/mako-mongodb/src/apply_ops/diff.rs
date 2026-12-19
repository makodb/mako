//! Version 2 oplog diffs use literal field names, including dots. Apply a
//! diff to a private pre-image so an error can never leave a partial row.
use super::*;

// Limit the aggregate sparse expansion of one input, including sub-arrays.
// The encoded document is checked against the BSON size limit on write.
const MAX_PADDING: usize = 1_000_000;

pub(super) fn apply(mut document: Document, delta: &Document) -> Result<Document> {
    let mut remaining = MAX_PADDING;
    object(&mut document, delta, &mut remaining)?;
    Ok(document)
}

fn child(current: &mut Bson, delta: &Document, budget: &mut usize) -> Result<()> {
    match (current, delta.get_bool("a") == Ok(true)) {
        (Bson::Array(values), true) => array(values, delta, budget),
        (Bson::Document(doc), false) => object(doc, delta, budget),
        (value, _) => {
            *value = Bson::Null;
            Ok(())
        }
    }
}

fn object(doc: &mut Document, delta: &Document, budget: &mut usize) -> Result<()> {
    if delta.is_empty() {
        return Err(Error::new(
            4770500,
            "Location4770500",
            "Expected diff to be non-empty",
        ));
    }
    let mut last = 0;
    for (section, payload) in delta {
        crate::session_cache::check_interrupt()?;
        let key = section
            .as_str()
            .ok_or_else(|| Error::bad_value("invalid diff section"))?;
        let rank = match key {
            "d" => 1,
            "u" => 2,
            "i" => 3,
            "b" => 4,
            name if name.starts_with('s') => 5,
            _ => 0,
        };
        let initial = key.chars().next().unwrap_or_default();
        if rank < last || rank == last && rank < 5 {
            return Err(Error::new(
                4770503,
                "Location4770503",
                format!("Unexpected section: {initial} in document diff"),
            ));
        }
        last = rank;
        let fields = payload.as_document().ok_or_else(|| {
            Error::new(
                4770507,
                "Location4770507",
                format!("Expected {initial} section to be type object"),
            )
        })?;
        match rank {
            1 => {
                for (name, _) in fields {
                    doc.remove(name);
                }
            }
            2 => {
                for (name, value) in fields {
                    doc.insert(name, value.clone());
                }
            }
            3 => {
                for (name, value) in fields {
                    doc.remove(name);
                    doc.insert(name, value.clone());
                }
            }
            4 => return Err(Error::unsupported("binary oplog deltas are not supported")),
            _ => {
                if let Some(current) = doc.get_mut(&key[1..]) {
                    child(current, fields, budget)?;
                }
            }
        }
    }
    Ok(())
}

fn extend(values: &mut Vec<Bson>, length: usize, budget: &mut usize) -> Result<()> {
    let count = length.saturating_sub(values.len());
    if count > *budget || values.try_reserve(count).is_err() {
        return Err(Error::new(
            10334,
            "BSONObjectTooLarge",
            "array diff exceeds expansion limit",
        ));
    }
    *budget -= count;
    if count != 0 {
        values.resize(length, Bson::Null);
    }
    Ok(())
}

fn array(values: &mut Vec<Bson>, delta: &Document, budget: &mut usize) -> Result<()> {
    let mut previous = None;
    for (name, value) in delta {
        crate::session_cache::check_interrupt()?;
        let key = name
            .as_str()
            .ok_or_else(|| Error::bad_value("invalid array diff key"))?;
        if key == "a" {
            continue;
        }
        if key == "l" {
            let length = value
                .as_i32()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| Error::bad_value("invalid array diff length"))?;
            extend(values, length, budget)?;
            values.truncate(length);
            continue;
        }
        let index =
            key.get(1..)
                .and_then(|v| v.parse::<u32>().ok())
                .ok_or_else(|| Error::bad_value("invalid array diff index"))? as usize;
        if previous.is_some_and(|i| i >= index) {
            return Err(Error::bad_value("out-of-order array diff index"));
        }
        previous = Some(index);
        extend(values, index.saturating_add(1), budget)?;
        if key.starts_with('u') {
            values[index] = value.clone();
        } else if key.starts_with('s') {
            let fields = value
                .as_document()
                .ok_or_else(|| Error::bad_value("invalid array sub-diff"))?;
            child(&mut values[index], fields, budget)?;
        } else {
            return Err(Error::bad_value("invalid array diff section"));
        }
    }
    Ok(())
}
