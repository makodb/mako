//! Wildcard indexes flatten selected objects. Each path is an ascending
//! component, followed by a value in the requested wildcard direction.
use super::{Node, Pattern};
use crate::error::{Error, Result};
use bson::{Bson, Document, FieldName, FieldPath};
use std::borrow::Cow;

impl Node {
    fn select<'a>(
        &self,
        name: &FieldName,
        value: &'a Bson,
        include: bool,
    ) -> Option<Cow<'a, Bson>> {
        match self.children.get(name) {
            Some(node) => node.project(value, include),
            None => (!include).then_some(Cow::Borrowed(value)),
        }
    }

    // Projection precedes flattening. An object or array emptied by the
    // projection still emits a key. A missing field emits nothing.
    fn project<'a>(&self, value: &'a Bson, include: bool) -> Option<Cow<'a, Bson>> {
        if let Some(keep) = self.flag {
            return keep.then_some(Cow::Borrowed(value));
        }
        match value {
            Bson::Document(doc) => Some(Cow::Owned(Bson::Document(
                doc.iter()
                    .filter_map(|(name, item)| {
                        self.select(name, item, include)
                            .map(|v| (name.clone(), v.into_owned()))
                    })
                    .collect(),
            ))),
            Bson::Array(values) => Some(Cow::Owned(Bson::Array(
                values
                    .iter()
                    // A projection through an array only visits its direct
                    // object elements. A nested array is an atomic value.
                    .filter_map(|item| match item {
                        Bson::Array(_) => (!include).then(|| item.clone()),
                        _ => self.project(item, include).map(Cow::into_owned),
                    })
                    .collect(),
            ))),
            _ => (!include).then_some(Cow::Borrowed(value)),
        }
    }
}

fn regular<'a>(mut doc: &'a Document, path: &[FieldName]) -> Result<Option<&'a Bson>> {
    for (i, part) in path.iter().enumerate() {
        let Some(value) = doc.get(part) else {
            return Ok(None);
        };
        if matches!(value, Bson::Array(_)) {
            return Err(Error::new(
                7246301,
                "Location7246301",
                format!(
                    "field {} cannot be indexed as an array (multikey)",
                    path[i..].join_names(".")
                ),
            ));
        }
        if i + 1 == path.len() {
            return Ok(Some(value));
        }
        let Some(nested) = value.as_document() else {
            return Ok(None);
        };
        doc = nested;
    }
    Ok(None)
}

struct Generator<'a, F> {
    position: usize,
    values: Vec<Bson>,
    metadata: &'a mut super::Paths,
    visit: F,
    emitted: bool,
}

impl<F: FnMut(&[Bson]) -> Result<bool>> Generator<'_, F> {
    fn leaf(&mut self, path: &[FieldName], value: &Bson) -> Result<bool> {
        let field = path.join_names(".");
        self.values[self.position] = match field.into_string() {
            Ok(path) => Bson::String(path),
            Err(e) => Bson::RawString(e.into_bytes()),
        };
        self.values[self.position + 1] = value.clone();
        self.emitted = true;
        (self.visit)(&self.values)
    }

    fn walk(&mut self, path: &mut Vec<FieldName>, value: &Bson, in_array: bool) -> Result<bool> {
        match value {
            Bson::Document(doc) if !doc.is_empty() => {
                for (name, child) in doc {
                    if name.contains('.') {
                        continue;
                    }
                    path.push(name.clone());
                    let more = self.walk(path, child, false)?;
                    path.pop();
                    if !more {
                        return Ok(false);
                    }
                }
            }
            Bson::Array(values) if !in_array => {
                self.metadata.insert(path.join_names("."));
                if values.is_empty() {
                    return self.leaf(path, &Bson::Undefined);
                }
                for item in values {
                    if !self.walk(path, item, true)? {
                        return Ok(false);
                    }
                }
            }
            _ => return self.leaf(path, value),
        }
        Ok(true)
    }
}

impl Pattern {
    pub(crate) fn keys(
        &self,
        doc: &Document,
        fields: &[(Vec<FieldName>, bool)],
        metadata: &mut super::Paths,
        visit: impl FnMut(&[Bson]) -> Result<bool>,
    ) -> Result<()> {
        let mut values = vec![Bson::Null; fields.len()];
        let mut any = false;
        for (i, (path, _)) in fields.iter().enumerate() {
            if i == self.position || i == self.position + 1 {
                continue;
            }
            if let Some(value) = regular(doc, path)? {
                any = true;
                values[i] = value.clone();
            }
        }
        let mut generator = Generator {
            position: self.position,
            values,
            metadata,
            visit,
            emitted: false,
        };
        let mut path = Vec::new();
        for (name, value) in doc {
            if name.contains('.') {
                continue;
            }
            if let Some(value) = self
                .selection
                .root
                .select(name, value, self.selection.include)
            {
                path.push(name.clone());
                if !generator.walk(&mut path, &value, false)? {
                    return Ok(());
                }
                path.pop();
            }
        }
        if !generator.emitted && any {
            // A regular term alone makes a compound wildcard index nonempty.
            generator.values[self.position] = Bson::MinKey;
            generator.values[self.position + 1] = Bson::MinKey;
            (generator.visit)(&generator.values)?;
        }
        Ok(())
    }
}
