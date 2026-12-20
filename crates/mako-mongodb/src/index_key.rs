//! Compound index keys. Paths sharing an array advance together;
//! independent arrays cannot produce a Cartesian product in an ordered index.
use crate::error::{Error, Result};
use bson::FieldPath;
use bson::{Bson, Document};
use std::collections::BTreeSet;
mod retained;

#[cfg(test)]
#[path = "index_key_hashed_tests.rs"]
mod hashed_tests;

pub(crate) type MultikeyPaths = Vec<BTreeSet<usize>>;

pub(crate) struct Keys {
    pub values: BTreeSet<Vec<u8>>,
    pub multikey: MultikeyPaths,
    pub wildcard_paths: crate::wildcard::Paths,
}

pub(crate) struct Pattern {
    ordering: crate::collation::Collation,
    fields: Vec<(Vec<bson::FieldName>, bool)>,
    hashed: Option<usize>,
    geographic: Option<crate::geo::keys::Pattern>,
    text: Option<Box<crate::text_search::index::Pattern>>,
    wildcard: Option<Box<crate::wildcard::Pattern>>,
    sparse: bool,
    bucket: bool,
    partial: Option<Box<crate::query::Query>>,
}

#[derive(Clone, Copy)]
enum Cursor<'a> {
    Object(Option<&'a Document>, usize),
    Value(Option<&'a Bson>),
    Array(&'a Vec<Bson>, usize),
}

impl Pattern {
    pub fn new(spec: &Document) -> Result<Self> {
        let ordering = crate::collation::Collation::for_index(spec)?;
        let _scope = ordering.enter();
        let key = spec
            .get_document("key")
            .map_err(|_| Error::new(1, "InternalError", "missing ordered index key pattern"))?;
        if key.len() > 32 {
            return Err(Error::new(13103, "Location13103", "too many compound keys"));
        }
        let mut fields: Vec<_> = key
            .iter()
            .map(|(path, direction)| {
                Ok((
                    path.split('.').collect(),
                    crate::compare::compare(direction, &Bson::Int32(0))?
                        == std::cmp::Ordering::Less,
                ))
            })
            .collect::<Result<_>>()?;
        let wildcard = crate::wildcard::Pattern::new(spec)?.map(Box::new);
        if let Some(pattern) = &wildcard {
            fields.insert(pattern.position, (vec!["$_path".into()], false));
        }
        Ok(Self {
            ordering,
            fields,
            wildcard,
            geographic: crate::geo::keys::Pattern::new(spec)?,
            text: crate::text_search::index::Pattern::new(spec)?.map(Box::new),
            hashed: key
                .values()
                .position(|kind| kind.as_str() == Some("hashed")),
            sparse: spec.get_bool("sparse").unwrap_or(false),
            bucket: spec.contains_key("originalSpec"),
            partial: spec
                .get_document("partialFilterExpression")
                .ok()
                .map(crate::query::Query::parse_partial)
                .transpose()?
                .map(Box::new),
        })
    }

    pub fn keys(&self, document: &Document) -> Result<BTreeSet<Vec<u8>>> {
        Ok(self.keys_with_paths(document)?.values)
    }

    /// A key may have an ordered clustered _id before the fixed locator.
    /// Decode exactly the index components to get its logical extent.
    pub fn logical_key<'a>(&self, key: &'a [u8]) -> Result<&'a [u8]> {
        let invalid = || Error::new(1, "InternalError", "invalid secondary index key");
        let mut end = 0;
        for (_, descending) in &self.fields {
            end += crate::ordered_key::component_len(
                key.get(end..).ok_or_else(invalid)?,
                *descending,
            )?;
        }
        if end + 12 > key.len() {
            return Err(invalid());
        }
        Ok(&key[..end])
    }

    pub fn validate_decoded_depth(&self, key: &[u8]) -> Result<()> {
        let invalid = || Error::new(1, "InternalError", "invalid secondary index key");
        // Secondary tree keys end with a record locator, outside the BSON key.
        let end = key.len().checked_sub(12).ok_or_else(invalid)?;
        let mut remaining = &key[..end];
        for (position, (_, descending)) in self.fields.iter().enumerate() {
            if position + 1 == self.fields.len() {
                // No later component needs locating, so a final scalar can
                // bypass payload traversal (notably for very long strings).
                return crate::ordered_key::validate_decoded_depth(remaining, *descending);
            }
            let length = crate::ordered_key::checked_component_len(remaining, *descending)?;
            remaining = remaining.get(length..).ok_or_else(invalid)?;
        }
        Ok(())
    }

    pub fn empty_paths(&self) -> MultikeyPaths {
        vec![BTreeSet::new(); self.fields.len()]
    }

    pub fn valid_paths(&self, paths: &MultikeyPaths) -> bool {
        paths.len() == self.fields.len()
            && paths
                .iter()
                .zip(&self.fields)
                .all(|(paths, (field, _))| paths.iter().all(|offset| *offset < field.len()))
    }

    pub fn keys_with_paths(&self, document: &Document) -> Result<Keys> {
        let _scope = self.ordering.enter();
        let mut keys = Keys {
            values: BTreeSet::new(),
            multikey: self.empty_paths(),
            wildcard_paths: Default::default(),
        };
        if let Some(filter) = &self.partial {
            if !filter.matches(document)? {
                return Ok(keys);
            }
        }
        if self.bucket {
            for (parts, _) in &self.fields {
                if parts.first().is_none_or(|p| p != "control") {
                    continue;
                }
                let mut current = Some(document);
                for field in parts {
                    let Some(v) = current.and_then(|doc| doc.get(field)) else {
                        break;
                    };
                    if matches!(v, Bson::Array(_)) {
                        return Err(Error::new(
                            5930501,
                            "Location5930501",
                            "Indexed measurement field contains an array value",
                        ));
                    }
                    current = v.as_document();
                }
            }
        }
        self.visit(
            document,
            &mut keys.multikey,
            &mut keys.wildcard_paths,
            &mut |key, _| {
                keys.values.insert(key);
                Ok(true)
            },
        )?;
        // validate can clear the index-level flag without discarding the
        // per-path history retained for wildcard planning.
        if let Some(pattern) = &self.wildcard {
            if !keys.wildcard_paths.is_empty() {
                keys.multikey[pattern.position + 1].insert(0);
            }
        }
        if let Some(text) = &self.text {
            // An index scan must de-duplicate the record if one string
            // produces multiple distinct terms, even without BSON arrays.
            if keys.values.len() > 1 {
                keys.multikey[text.term].insert(0);
            }
        }
        Ok(keys)
    }

    /// Recover the BSON representation of a component from a live document.
    /// Ordered keys deliberately merge numeric types. The first generated
    /// tuple preserves the type chosen when duplicate array keys are removed.
    pub fn value_for_key(&self, document: &Document, key: &[u8], field: usize) -> Result<Bson> {
        let _scope = self.ordering.enter();
        let logical = self.logical_key(key)?;
        let mut found = None;
        self.visit(
            document,
            &mut self.empty_paths(),
            &mut Default::default(),
            &mut |candidate, cursors| {
                if candidate == logical {
                    let Cursor::Value(value) = cursors[field] else {
                        unreachable!("complete index tuple")
                    };
                    found = Some(value.unwrap_or(&Bson::Null).clone());
                    return Ok(false);
                }
                Ok(true)
            },
        )?;
        found.ok_or_else(|| Error::new(1, "InternalError", "index key has no document value"))
    }

    /// Recover the incoming typed tuple before a unique key gains its locator.
    pub fn document_for_key(&self, document: &Document, key: &[u8]) -> Result<Document> {
        let _scope = self.ordering.enter();
        let mut found = None;
        self.visit(
            document,
            &mut self.empty_paths(),
            &mut Default::default(),
            &mut |candidate, cursors| {
                if candidate != key {
                    return Ok(true);
                }
                let mut values = Document::new();
                for (field, ((path, _), cursor)) in self.fields.iter().zip(cursors).enumerate() {
                    let Cursor::Value(value) = cursor else {
                        unreachable!("complete index tuple");
                    };
                    let component = self.component(field, value.unwrap_or(&Bson::Null))?;
                    values.insert(path.join_names("."), retained::normalized_nan(&component));
                }
                found = Some(values);
                Ok(false)
            },
        )?;
        found.ok_or_else(|| Error::new(1, "InternalError", "index key has no document value"))
    }

    fn component<'a>(&self, field: usize, value: &'a Bson) -> Result<std::borrow::Cow<'a, Bson>> {
        use std::borrow::Cow;
        // Wildcard paths denote field names and always compare bytewise.
        let value = if self.ordering.spec().is_some()
            && !self.wildcard.as_ref().is_some_and(|w| w.position == field)
        {
            Cow::Owned(crate::collation::comparison_value(value)?)
        } else {
            Cow::Borrowed(value)
        };
        if self.hashed == Some(field) {
            Ok(Cow::Owned(crate::expression::hashed_index_key(&value)?))
        } else {
            Ok(value)
        }
    }

    fn resolve<'a>(&self, field: usize, cursor: Cursor<'a>) -> Cursor<'a> {
        let Cursor::Object(mut object, mut offset) = cursor else {
            return cursor;
        };
        let path = &self.fields[field].0;
        while let Some(document) = object {
            let Some(value) = document.get(&path[offset]) else {
                break;
            };
            offset += 1;
            if let Bson::Array(array) = value {
                return Cursor::Array(array, offset);
            }
            if offset == path.len() {
                return Cursor::Value(Some(value));
            }
            object = value.as_document();
        }
        Cursor::Value(None)
    }

    fn visit(
        &self,
        document: &Document,
        paths: &mut MultikeyPaths,
        wildcard_paths: &mut crate::wildcard::Paths,
        visitor: &mut impl FnMut(Vec<u8>, &[Cursor<'_>]) -> Result<bool>,
    ) -> Result<()> {
        if let Some(wildcard) = &self.wildcard {
            return wildcard.keys(document, &self.fields, wildcard_paths, |components| {
                let cursors = components.iter().map(|v| Cursor::Value(Some(v))).collect();
                self.expand(cursors, paths, visitor)
            });
        }
        if let Some(text) = &self.text {
            return text.keys(document, &self.fields, |components| {
                let cursors = components.iter().map(|v| Cursor::Value(Some(v))).collect();
                self.expand(cursors, paths, visitor)
            });
        }
        let Some(geographic) = &self.geographic else {
            self.expand(
                vec![Cursor::Object(Some(document), 0); self.fields.len()],
                paths,
                visitor,
            )?;
            return Ok(());
        };
        let Some(columns) = geographic.columns(document, &self.fields, paths)? else {
            return Ok(());
        };
        // Geographic components are independent. Visit their product without
        // allocating all tuples, and use the ordinary BSON encoder for each.
        let mut offsets = vec![0; columns.len()];
        loop {
            crate::session_cache::check_interrupt()?;
            let cursors = columns
                .iter()
                .zip(&offsets)
                .map(|(values, &offset)| Cursor::Value(Some(&values[offset])))
                .collect();
            if !self.expand(cursors, paths, visitor)? {
                break;
            }
            let mut i = columns.len();
            loop {
                if i == 0 {
                    return Ok(());
                }
                i -= 1;
                offsets[i] += 1;
                if offsets[i] < columns[i].len() {
                    break;
                }
                offsets[i] = 0;
            }
        }
        Ok(())
    }

    fn expand(
        &self,
        mut cursors: Vec<Cursor<'_>>,
        paths: &mut MultikeyPaths,
        visitor: &mut impl FnMut(Vec<u8>, &[Cursor<'_>]) -> Result<bool>,
    ) -> Result<bool> {
        let mut array: Option<(&Vec<Bson>, &bson::FieldName)> = None;
        for (field, cursor) in cursors.iter_mut().enumerate() {
            *cursor = self.resolve(field, *cursor);
            if let Cursor::Array(values, offset) = cursor {
                if self.hashed.is_some() {
                    let mut message = b"Error: hashed indexes do not currently support array values. Found array at path: ".to_vec();
                    message.extend_from_slice(
                        self.fields[field].0[..*offset].join_names(".").as_bytes(),
                    );
                    return Err(Error::from_bytes(16766, "Location16766", message));
                }
                paths[field].insert(*offset - 1);
                let component = &self.fields[field].0[*offset - 1];
                if let Some((other, previous)) = array {
                    if !std::ptr::eq(other, *values) {
                        let mut message = b"cannot index parallel arrays [".to_vec();
                        message.extend_from_slice(component.as_bytes());
                        message.extend_from_slice(b"] [");
                        message.extend_from_slice(previous.as_bytes());
                        message.push(b']');
                        return Err(Error::from_bytes(171, "CannotIndexParallelArrays", message));
                    }
                }
                array = Some((*values, component));
                if self.fields[field]
                    .0
                    .get(*offset)
                    .is_some_and(|part| part.bytes().all(|byte| byte.is_ascii_digit()))
                {
                    return Err(Error::unsupported(
                        "numeric index path components through arrays are not implemented",
                    ));
                }
            }
        }
        let Some((array, _)) = array else {
            if self.sparse
                && cursors
                    .iter()
                    .all(|cursor| matches!(cursor, Cursor::Value(None)))
            {
                return Ok(true);
            }
            let mut key = Vec::new();
            for (field, cursor) in cursors.iter().enumerate() {
                let Cursor::Value(value) = cursor else {
                    unreachable!("all paths have reached a value")
                };
                let value = value.unwrap_or(&Bson::Null);
                let mut component =
                    crate::ordered_key::encode(self.component(field, value)?.as_ref())?;
                if self.fields[field].1 {
                    for byte in &mut component {
                        *byte = !*byte;
                    }
                }
                key.extend(component);
            }
            return visitor(key, &cursors);
        };
        // An empty terminal array has an undefined key; an empty array before
        // the end of a path has a missing field. Nested terminal arrays remain
        // values rather than being recursively flattened.
        let empty = Bson::Undefined;
        let values = if array.is_empty() {
            std::slice::from_ref(&empty)
        } else {
            array.as_slice()
        };
        for value in values {
            let next = cursors
                .iter()
                .enumerate()
                .map(|(field, cursor)| match *cursor {
                    Cursor::Array(_, offset) if offset == self.fields[field].0.len() => {
                        Cursor::Value(Some(value))
                    }
                    Cursor::Array(_, offset) => Cursor::Object(value.as_document(), offset),
                    cursor => cursor,
                })
                .collect();
            if !self.expand(next, paths, visitor)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parallel_array_components_match_captured_insert_errors() {
        fn decode(text: &str) -> Document {
            let bytes: Vec<_> = text
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            crate::codec::decode(&bytes).unwrap()
        }
        let mut count = 0;
        for line in include_str!("../tests/fixtures/index_parallel_arrays.tsv").lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let spec = decode(fields[1]);
            let document = decode(fields[2]);
            let actual = match Pattern::new(&spec).unwrap().keys_with_paths(&document) {
                Ok(keys) => {
                    assert!(!keys.values.is_empty());
                    Document::new()
                }
                Err(error) => {
                    bson::doc! {"code": error.code, "errmsg": String::from_utf8(error.message).unwrap()}
                }
            };
            assert_eq!(
                actual,
                decode(fields[3]),
                "case {}: {document:?}",
                fields[0]
            );
            count += 1;
        }
        assert_eq!(count, 80);
    }

    use super::*;
    use bson::doc;

    #[test]
    fn array_path_metadata_matches_reference_explain() {
        let mut count = 0;
        for line in include_str!("../tests/fixtures/index_multikey.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let (number, text) = line.split_once('\t').unwrap();
            let bytes: Vec<_> = text
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let key = case.get_document("pattern").unwrap();
            let pattern =
                Pattern::new(&doc! {"key":key,"sparse":case.get_bool("sparse").unwrap()}).unwrap();
            let generated = pattern.keys_with_paths(case.get_document("document").unwrap());
            if let Ok(code) = case.get_i32("error") {
                assert_eq!(generated.err().unwrap().code, code, "case {number}");
                assert_eq!(case.get_document("before"), case.get_document("after"));
            } else {
                let generated = generated.unwrap();
                let expected = case.get_document("after").unwrap();
                let paths = expected.get_document("multiKeyPaths").unwrap();
                for (field, (name, _)) in key.iter().enumerate() {
                    let expected: BTreeSet<_> = paths
                        .get_array(name)
                        .unwrap()
                        .iter()
                        .map(|value| value.as_str().unwrap().split('.').count() - 1)
                        .collect();
                    assert_eq!(
                        generated.multikey[field], expected,
                        "case {number} field {name}"
                    );
                }
                assert_eq!(
                    generated.multikey.iter().any(|path| !path.is_empty()),
                    expected.get_bool("isMultiKey").unwrap(),
                    "case {number}"
                );
                assert_eq!(
                    case.get_document("after"),
                    case.get_document("deleted"),
                    "case {number}"
                );
            }
            count += 1;
        }
        assert_eq!(count, 180);
    }

    #[test]
    fn key_counts_and_unique_collisions_match_reference() {
        let mut counts = 0;
        let mut collisions = 0;
        for line in include_str!("../tests/fixtures/index_keys.tsv")
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (number, text) = line.split_once('\t').unwrap();
            let bytes: Vec<_> = text
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let pattern = Pattern::new(&doc! {
                "key":case.get_document("pattern").unwrap(),
                "sparse":case.get_bool("sparse").unwrap()
            })
            .unwrap();
            let keys = pattern.keys(case.get_document("document").unwrap());
            counts += 1;
            if let Ok(code) = case.get_i32("error") {
                assert_eq!(keys.err().unwrap().code, code, "case {number}: {case:?}");
                continue;
            }
            let keys = keys.unwrap_or_else(|error| panic!("case {number}: {error}"));
            assert_eq!(
                keys.len(),
                case.get_i32("count").unwrap() as usize,
                "case {number}: {case:?}"
            );
            for other in case.get_array("collisions").unwrap() {
                let other = other.as_document().unwrap();
                let found = match pattern.keys(other.get_document("document").unwrap()) {
                    Err(error) => error.code,
                    Ok(other) => {
                        if keys.is_disjoint(&other) {
                            0
                        } else {
                            11000
                        }
                    }
                };
                assert_eq!(
                    found,
                    other.get_i32("code").unwrap(),
                    "case {number}: {case:?}, other {other:?}"
                );
                collisions += 1;
            }
        }
        assert_eq!(counts, 648);
        assert!(collisions > 4000);
    }
}
