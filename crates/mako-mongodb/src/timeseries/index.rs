//! Translate measurement index paths to their physical bucket components.
use bson::{Document, FieldName};

pub(crate) fn meta_path(meta: Option<&str>, key: &FieldName) -> Option<FieldName> {
    let tail = key.as_bytes().strip_prefix(meta?.as_bytes())?;
    (tail.is_empty() || tail.starts_with(b"."))
        .then(|| FieldName::from_bytes([b"meta".as_slice(), tail].concat()))
}

pub(crate) fn physical_key(meta: Option<&str>, logical: &Document) -> Document {
    let mut key = Document::new();
    for (name, order) in logical {
        if let Some(path) = meta_path(meta, name) {
            key.insert(path, order.clone());
            continue;
        }
        let path = |prefix: &[u8]| FieldName::from_bytes([prefix, name.as_bytes()].concat());
        if order.as_str() == Some("2dsphere") {
            key.insert(path(b"data."), "2dsphere_bucket");
            continue;
        }
        let mut bounds = [b"control.min.", b"control.max."];
        if crate::key::numeric_i32(order).ok().flatten() == Some(-1) {
            bounds.reverse();
        }
        for prefix in bounds {
            key.insert(path(prefix), order.clone());
        }
    }
    key
}
