//! Compound simple-collation keys. Paths sharing an array advance together;
//! independent arrays cannot produce a Cartesian product in an ordered index.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::collections::BTreeSet;

pub(crate) struct Pattern {
    fields: Vec<(Vec<String>, bool)>,
    sparse: bool,
}

#[derive(Clone, Copy)]
enum Cursor<'a> {
    Object(Option<&'a Document>, usize),
    Value(Option<&'a Bson>),
    Array(&'a Vec<Bson>, usize),
}

impl Pattern {
    pub fn new(spec: &Document) -> Result<Self> {
        let key = spec
            .get_document("key")
            .map_err(|_| Error::new(1, "InternalError", "missing ordered index key pattern"))?;
        if key.len() > 32 {
            return Err(Error::new(13103, "Location13103", "too many compound keys"));
        }
        let fields = key
            .iter()
            .map(|(path, direction)| {
                Ok((
                    path.split('.').map(str::to_owned).collect(),
                    crate::compare::compare(direction, &Bson::Int32(0))?
                        == std::cmp::Ordering::Less,
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            fields,
            sparse: spec.get_bool("sparse").unwrap_or(false),
        })
    }

    pub fn keys(&self, document: &Document) -> Result<BTreeSet<Vec<u8>>> {
        let cursors = vec![Cursor::Object(Some(document), 0); self.fields.len()];
        let mut keys = BTreeSet::new();
        self.expand(cursors, &mut keys)?;
        Ok(keys)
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

    fn expand(&self, mut cursors: Vec<Cursor<'_>>, keys: &mut BTreeSet<Vec<u8>>) -> Result<()> {
        let mut array: Option<&Vec<Bson>> = None;
        for (field, cursor) in cursors.iter_mut().enumerate() {
            *cursor = self.resolve(field, *cursor);
            if let Cursor::Array(values, offset) = cursor {
                if array.is_some_and(|other| !std::ptr::eq(other, *values)) {
                    return Err(Error::new(
                        171,
                        "CannotIndexParallelArrays",
                        "cannot index parallel arrays",
                    ));
                }
                array = Some(*values);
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
        let Some(array) = array else {
            if self.sparse
                && cursors
                    .iter()
                    .all(|cursor| matches!(cursor, Cursor::Value(None)))
            {
                return Ok(());
            }
            let mut key = Vec::new();
            for (field, cursor) in cursors.iter().enumerate() {
                let Cursor::Value(value) = cursor else {
                    unreachable!("all paths have reached a value")
                };
                let mut component = crate::ordered_key::encode(value.unwrap_or(&Bson::Null))?;
                if self.fields[field].1 {
                    for byte in &mut component {
                        *byte = !*byte;
                    }
                }
                key.extend(component);
            }
            keys.insert(key);
            return Ok(());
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
            self.expand(next, keys)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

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
