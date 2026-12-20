//! Encode reversible version 2 deltas with literal object field names.
//! When a change reorders fields or exceeds the nesting limit, use a full
//! replacement so replay always reconstructs the same BSON document.
use super::*;

use crate::update::{Log, Trace};

#[derive(Clone, Copy)]
struct Context<'a> {
    trace: Option<&'a Trace>,
    pipeline: bool,
}
impl<'a> Context<'a> {
    fn at(self, field: &bson::FieldName) -> Self {
        Self {
            trace: self.trace.and_then(|p| p.children.get(field)),
            ..self
        }
    }
}

pub(super) fn operation(before: &Document, after: &Document, log: &Log) -> Result<Document> {
    crate::session_cache::check_interrupt()?;
    let context = match log {
        Log::Replacement => return Ok(after.clone()),
        Log::Pipeline => Context {
            trace: None,
            pipeline: true,
        },
        Log::Modifiers(trace) => Context {
            trace: Some(trace),
            pipeline: false,
        },
    };
    let Some(delta) = object(context, before, after, 0) else {
        return Ok(after.clone());
    };
    // Pipeline updates compute a size-limited diff. The server includes
    // 15 bytes of version and section metadata in the comparison.
    if delta.is_empty()
        || (context.pipeline
            && crate::codec::encode(&delta)?.len() + 15 >= crate::codec::encode(after)?.len())
    {
        return Ok(after.clone());
    }
    Ok(doc! {"$v":2,"diff":delta})
}

fn object(
    context: Context<'_>,
    before: &Document,
    after: &Document,
    depth: usize,
) -> Option<Document> {
    if depth > 96 || before.source_field_names().is_some() || after.source_field_names().is_some() {
        return None;
    }
    let mut removed = Document::new();
    let mut updated = Document::new();
    let mut inserted = Document::new();
    let mut children = Vec::new();
    for key in before.keys() {
        if !after.contains_key(key) {
            removed.insert(key, false);
        }
    }
    let mut existing = before.keys().filter(|k| after.contains_key(*k));
    for (key, value) in after {
        let Some(old) = before.get(key) else {
            inserted.insert(key, value.clone());
            continue;
        };
        if !inserted.is_empty() || existing.next() != Some(key) {
            return None;
        }
        if equal(old, value) {
            continue;
        }
        if let Some(sub) = child(context.at(key), old, value, depth + 1) {
            children.push((key, sub));
        } else {
            updated.insert(key, value.clone());
        }
    }
    // Modifier paths are visited in update order. Preserve post-image
    // order for insertions because the replay appends those fields.
    let order = |a: &bson::FieldName, b: &bson::FieldName| {
        crate::update::path_order(std::slice::from_ref(a), std::slice::from_ref(b))
    };
    if !context.pipeline {
        for section in [&mut removed, &mut updated] {
            if section.len() > 1 {
                let mut fields = std::mem::take(section).into_iter().collect::<Vec<_>>();
                fields.sort_by(|a, b| order(&a.0, &b.0));
                section.extend(fields);
            }
        }
        children.sort_by(|a, b| order(a.0, b.0));
    }
    let mut out = Document::new();
    for (key, section) in [("d", removed), ("u", updated), ("i", inserted)] {
        if !section.is_empty() {
            out.insert(key, section);
        }
    }
    for (key, sub) in children {
        out.insert(format!("s{}", key.as_str()?), sub);
    }
    Some(out)
}

fn equal(left: &Bson, right: &Bson) -> bool {
    match (left, right) {
        (Bson::Double(x), Bson::Double(y)) => x.to_bits() == y.to_bits(),
        (Bson::Array(xs), Bson::Array(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| equal(x, y))
        }
        (Bson::Document(a), Bson::Document(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((k, x), (l, y))| k == l && equal(x, y))
        }
        _ => left == right,
    }
}

fn child(context: Context<'_>, old: &Bson, new: &Bson, depth: usize) -> Option<Document> {
    if depth > 96 || context.trace.is_some_and(|trace| trace.whole) {
        return None;
    }
    let delta = match (old, new) {
        (Bson::Document(a), Bson::Document(b)) => {
            object(context, a, b, depth).filter(|d| !d.is_empty())?
        }
        (Bson::Array(a), Bson::Array(b)) => array(context, a, b, depth)?,
        _ => return None,
    };
    if context.pipeline
        && crate::codec::encode(&delta).ok()?.len() >= crate::codec::value_size(new).ok()?
    {
        return None;
    }
    Some(delta)
}

fn array(context: Context<'_>, a: &[Bson], b: &[Bson], depth: usize) -> Option<Document> {
    let mut delta = doc! {"a":true};
    if a.len() > b.len() {
        delta.insert("l", b.len() as i32);
    }
    let filtered = context.trace.is_some_and(|trace| trace.filtered);
    for (index, val) in b.iter().enumerate() {
        let previous = a.get(index);
        if previous.is_some_and(|old| equal(old, val)) {
            continue;
        }
        if filtered {
            // Several selected elements but only one modification logs
            // that element. Two modifications replace the entire array.
            if delta.len() > 1 {
                return None;
            }
        } else {
            let nested = context.at(&index.to_string().into());
            if let Some(old) = previous {
                if let Some(sub) = child(nested, old, val, depth + 1) {
                    delta.insert(format!("s{index}"), sub);
                    continue;
                }
            } else if matches!(val, Bson::Null)
                && context.trace.is_some_and(|t| !t.append)
                && nested.trace.is_none()
            {
                // Omit implicit padding for sparse array updates. Applying
                // the explicit out-of-bounds assignment fills the gap.
                continue;
            }
        }
        delta.insert(format!("u{index}"), val.clone());
    }
    Some(delta)
}
