//! Split on top-level BSON element boundaries. Keep shared values between
//! requests so a long series of fragments needs only one event in memory.
use super::*;
use crate::expression_value::Value;
use bson::FieldName;

pub(super) struct Part {
    pub(super) value: Value,
    pub(super) token: Document,
    pub(super) token_bytes: usize,
}

fn too_large(size: usize, max: usize) -> Error {
    Error::new(7182500,"Location7182500",format!("Splitting change event failed: fragment size {size} is greater than maximum allowed fragment size {max}"))
}

pub(super) fn parts(value: Value, token: Document, enabled: bool) -> Result<VecDeque<Part>> {
    let bytes = crate::codec::encode(&token)?.len();
    // Reserve 8 KiB for the command plus the unsplit event's resume token.
    let maximum = (crate::expression::MAX_RESULT_BYTES - 8192).saturating_sub(bytes);
    if !enabled || value.bytes() <= maximum {
        value.validate_planned_document()?;
        return Ok(VecDeque::from([Part {
            value,
            token,
            token_bytes: bytes,
        }]));
    }
    let mut elements = Vec::new();
    for (name, child) in value.fields().ok_or_else(malformed)? {
        if name == "_id" || child.is_missing() {
            continue;
        }
        let size = child.bytes().saturating_add(name.len() + 2);
        elements.push((size, name, child));
    }
    elements.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    let mut elements = elements.into_iter().peekable();
    let mut parts = Vec::new();
    while elements.peek().is_some() {
        crate::session_cache::check_interrupt()?;
        let ordinal = parts.len() as u32;
        let id = token::fragment(&token, ordinal)?;
        let token_size = crate::codec::encode(&id)?.len();
        let fragment = doc! {"_id":&id,"splitEvent":{"fragment":ordinal as i32+1,"of":0}};
        // The executor also carries a copy of the token as its sort key.
        let mut size = crate::codec::encode(&fragment)?.len() + token_size + 18;
        let mut group = Vec::<(FieldName, Value)>::new();
        while let Some((bytes, name, child)) = elements.peek() {
            let next = size.saturating_add(*bytes);
            if next > maximum {
                if group.is_empty() {
                    return Err(too_large(next, maximum));
                }
                break;
            }
            group.push(((*name).clone(), (*child).clone()));
            size = next;
            elements.next();
        }
        parts.push((id, token_size, group));
    }
    if parts.is_empty() {
        return Err(too_large(value.bytes(), maximum));
    }
    let count = parts.len() as i32;
    parts
        .into_iter()
        .enumerate()
        .map(|(index, (token, token_bytes, group))| {
            let mut fields = vec![
                ("_id".into(), Value::from_document(token.clone())?),
                (
                    "splitEvent".into(),
                    Value::from_document(doc! {"fragment":index as i32+1,"of":count})?,
                ),
            ];
            fields.extend(group);
            Ok(Part {
                value: Value::object(fields),
                token,
                token_bytes,
            })
        })
        .collect()
}
