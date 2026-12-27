//! Extended and full BSON conformance checks for the missing-key scan.
//! A readable but nonconforming record still contributes to the checksum.
use super::*;
use bson::spec::ElementType;

const INVALID_UTF8: &str = "Found string that doesn't follow UTF-8 encoding.";

fn binary(value: &bson::Binary) -> Option<String> {
    let tag = u8::from(value.subtype);
    let size = value.bytes.len();
    match tag {
        2 | 3 => Some(format!("Use of deprecated BSON binary data subtype {tag}")),
        4 if size != 16 => Some(format!(
            "BSON UUID length should be 16 bytes. Found {size} instead."
        )),
        5 if size != 16 => Some(format!("MD5 must be 16 bytes, got {size} instead.")),
        10..=127 => Some(format!("Unknown BSON Binary Data Type {tag}")),
        _ => None,
    }
}

fn regex(options: &str) -> Option<String> {
    if let Some(invalid) = options.chars().find(|&ch| !"ilmsux".contains(ch)) {
        return Some(format!(
            "Valid regex options are [ i, l, m, s, u, x], but found '{invalid}' instead."
        ));
    }
    if !options.bytes().is_sorted() {
        return Some(format!(
            "Regex options should be in ascending alphabetical order. Found {options} instead."
        ));
    }
    None
}

fn field(path: &mut Vec<u8>, name: &[u8], value: &Bson, full: bool) -> Option<String> {
    let before = path.len();
    if before > 0 {
        path.push(b'.');
    }
    path.extend_from_slice(name);
    if full && std::str::from_utf8(name).is_err() {
        return Some(INVALID_UTF8.into());
    }
    let error = match value {
        Bson::RawString(_) if full => Some(INVALID_UTF8.into()),
        _ if matches!(
            value.element_type(),
            ElementType::Undefined
                | ElementType::Symbol
                | ElementType::DbPointer
                | ElementType::JavaScriptCodeWithScope
        ) =>
        {
            Some(format!(
                "Use of deprecated BSON type {}",
                value.element_type() as u8
            ))
        }
        Bson::RegularExpression(re) => regex(&re.options),
        Bson::Binary(bin) => binary(bin),
        Bson::Document(doc) => object(path, doc, full),
        Bson::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, val)| field(path, i.to_string().as_bytes(), val, full)),
        _ => None,
    };
    if error.is_none() {
        path.truncate(before);
    }
    error
}

fn object(path: &mut Vec<u8>, row: &Document, full: bool) -> Option<String> {
    if full {
        if let Some(names) = row.source_field_names() {
            let mut seen = std::collections::HashSet::new();
            if let Some(name) = names.iter().find(|name| !seen.insert(name.as_bytes())) {
                path.clear();
                path.extend_from_slice(name.as_bytes());
                return Some(format!(
                    "A BSON document contains a duplicate field name : {name}"
                ));
            }
        }
    }
    row.iter()
        .find_map(|(name, value)| field(path, name.as_bytes(), value, full))
}

fn record_name(meta: &crate::catalog::Collection, record: &[u8], id: &Bson) -> Result<String> {
    if meta.clustered() {
        let mut key = crate::key_string::index_key(&doc! {"_id":1}, &doc! {"_id":id.clone()})?;
        key.pop();
        return Ok(crate::collation::key_hex(&key));
    }
    Ok(crate::storage::record_id(record).map_or_else(
        || crate::collation::key_hex(&record[13..]),
        |n| n.to_string(),
    ))
}

pub(super) fn warning(
    options: &Options,
    meta: &crate::catalog::Collection,
    record: &[u8],
    row: &Document,
    id: &Bson,
) -> Result<Option<Document>> {
    if options.mode != Mode::Missing || options.validation == "kDefault" {
        return Ok(None);
    }
    let mut path = Vec::new();
    let Some(error) = object(&mut path, row, options.validation == "kFull") else {
        return Ok(None);
    };
    let mut message =
        format!("NonConformantBSON: {error} in element with field name '").into_bytes();
    message.extend(path);
    message.extend_from_slice(b"' in object with _id: ");
    let mut rendered = Vec::new();
    crate::bson_diagnostic::value(&mut rendered, id)?;
    for byte in rendered {
        if matches!(byte, b'"' | b'\\') {
            message.push(b'\\');
        }
        message.push(byte);
    }
    let object = if meta.clustered() {
        row.clone()
    } else {
        doc! {"_id":id.clone()}
    };
    let mut data = doc! {"success":false,"error":Bson::from_string_bytes(message),
    "context":{"recordID":record_name(meta,record,id)?,"objId":object},
    "dbCheckParameters":options.parameters()};
    // A diagnostic has to fit in the local capped collection even when
    // the clustered document already reaches the BSON object limit.
    if crate::codec::encode(&data)?.len() > crate::MAX_BSON_BYTES - 1024 {
        data.remove("error");
        data.insert(
            "error",
            "NonConformantBSON: diagnostic exceeds the BSON size limit",
        );
        data.insert("context", Document::new());
    }
    Ok(Some(data))
}
