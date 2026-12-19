//! Executor-specific allocation accounting for expression output limits.
use super::{Data, Inner, Value};
use bson::Bson;
use std::{collections::HashMap, sync::Arc};

impl Value {
    /// Values crossing from native grouping into a classic pipeline lose the
    /// legacy symbol tag. Terminal native output retains that tag. Walk shared
    /// containers once and retain their allocation accounting and byte payloads.
    pub fn classic_group_copy(&self) -> crate::error::Result<Self> {
        self.validate_classic_strings()?;
        let mut copies: HashMap<usize, Value> = HashMap::new();
        let mut pending = vec![(self, false)];
        while let Some((value, visited)) = pending.pop() {
            if copies.contains_key(&value.identity()) {
                continue;
            }
            let converted = match value.scalar() {
                Some(Bson::Symbol(text)) => Some(Bson::String(text.clone())),
                Some(Bson::RawLegacy(legacy)) => match legacy.as_ref() {
                    bson::RawLegacy::Symbol(bytes) => Some(Bson::from_string_bytes(bytes.clone())),
                    _ => None,
                },
                _ => None,
            };
            if let Some(converted) = converted {
                copies.insert(value.identity(), Value::from_bson(converted)?);
                continue;
            }
            let children = children(value);
            if !visited && !children.is_empty() {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|child| (child, false)));
                continue;
            }
            if children
                .iter()
                .all(|child| copies[&child.identity()].identity() == child.identity())
            {
                copies.insert(value.identity(), value.clone());
                continue;
            }
            let data = match value.data() {
                Data::Array(values) => Data::Array(
                    values
                        .iter()
                        .map(|child| copies[&child.identity()].clone())
                        .collect(),
                ),
                Data::Object {
                    fields,
                    index,
                    metadata,
                } => Data::Object {
                    metadata: metadata.clone(),
                    fields: fields
                        .iter()
                        .map(|(name, child)| (name.clone(), copies[&child.identity()].clone()))
                        .collect(),
                    index: index.clone(),
                },
                Data::Missing | Data::Scalar(_) => unreachable!(),
            };
            copies.insert(
                value.identity(),
                Self(Arc::new(Inner {
                    data,
                    bytes: value.bytes(),
                    memory: value.0.memory,
                    depth: value.depth(),
                    budget: value.0.budget.clone(),
                    source_bson: value.0.source_bson,
                    array_set: value.0.array_set,
                    has_missing: value.0.has_missing,
                    classic_snapshot: value.0.classic_snapshot.clone(),
                })),
            );
        }
        let result = copies.remove(&self.identity()).unwrap();
        result.validate_classic_strings()?;
        Ok(result)
    }

    /// Constants become native containers in the newer executor. Preserve the
    /// classic budget separately, including cache state and shared descendants.
    pub fn native_copy(&self) -> Self {
        if matches!(self.data(), Data::Missing | Data::Scalar(_)) {
            return self.clone();
        }
        let mut copies: HashMap<usize, Value> = HashMap::new();
        let mut pending = vec![(self, false)];
        while let Some((value, visited)) = pending.pop() {
            if copies.contains_key(&value.identity()) {
                continue;
            }
            if matches!(value.data(), Data::Missing | Data::Scalar(_)) {
                copies.insert(value.identity(), value.clone());
                continue;
            }
            let children = children(value);
            if !visited && !children.is_empty() {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|child| (child, false)));
                continue;
            }
            let data = match value.data() {
                Data::Array(values) => Data::Array(
                    values
                        .iter()
                        .map(|child| copies[&child.identity()].clone())
                        .collect(),
                ),
                Data::Object {
                    fields,
                    index,
                    metadata,
                } => Data::Object {
                    metadata: metadata.clone(),
                    fields: fields
                        .iter()
                        .map(|(name, child)| (name.clone(), copies[&child.identity()].clone()))
                        .collect(),
                    index: index.clone(),
                },
                Data::Missing | Data::Scalar(_) => unreachable!(),
            };
            copies.insert(
                value.identity(),
                Self(Arc::new(Inner {
                    data,
                    bytes: value.bytes(),
                    memory: value.0.memory,
                    depth: value.depth(),
                    budget: value.0.budget.clone(),
                    source_bson: false,
                    array_set: value.0.array_set,
                    has_missing: value.0.has_missing,
                    classic_snapshot: value.0.classic_snapshot.clone(),
                })),
            );
        }
        copies.remove(&self.identity()).unwrap()
    }

    pub fn expression_memory(&self, classic: bool) -> usize {
        if classic {
            return self.0.budget.size(self, &mut HashMap::new(), true);
        }
        let mut sizes: HashMap<usize, usize> = HashMap::new();
        let mut pending = vec![(self, false)];
        while let Some((value, visited)) = pending.pop() {
            if sizes.contains_key(&value.identity()) {
                continue;
            }
            if value.0.source_bson {
                sizes.insert(value.identity(), value.bytes().saturating_add(9));
                continue;
            }
            let children = children(value);
            if !visited && !children.is_empty() {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|child| (child, false)));
                continue;
            }
            let base = match value.data() {
                Data::Array(_) => {
                    if value.0.array_set {
                        57
                    } else {
                        33
                    }
                }
                Data::Object { fields, .. } => fields
                    .iter()
                    .fold(81usize, |size, (name, _)| size.saturating_add(name.len())),
                Data::Missing => 9,
                Data::Scalar(scalar) => match scalar {
                    Bson::Null
                    | Bson::Undefined
                    | Bson::MinKey
                    | Bson::MaxKey
                    | Bson::Boolean(_)
                    | Bson::Int32(_)
                    | Bson::Int64(_)
                    | Bson::Double(_)
                    | Bson::DateTime(_)
                    | Bson::Timestamp(_) => 9,
                    Bson::String(value) if value.len() <= 7 && !value.contains('\0') => 9,
                    Bson::RawString(value) if value.len() <= 7 && !value.contains(&0) => 9,
                    _ => value.bytes().saturating_add(9),
                },
            };
            let size = children.iter().fold(base, |size, child| {
                size.saturating_add(sizes[&child.identity()])
            });
            sizes.insert(value.identity(), size);
        }
        sizes[&self.identity()]
    }
}

fn children(value: &Value) -> Vec<&Value> {
    match value.data() {
        Data::Missing | Data::Scalar(_) => Vec::new(),
        Data::Array(values) => values.iter().collect(),
        Data::Object { fields, .. } => fields.iter().map(|(_, child)| child).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_allocation_snapshot_survives_later_reads_and_storage() {
        // MongoDB 8.0.38 reports 173 before s is cached and 357 afterward,
        // but later cache growth does not change an existing size snapshot.
        for accessed_first in [false, true] {
            let value =
                Value::from_bson(Bson::Document(bson::doc! { "s": "x".repeat(32) })).unwrap();
            value.enable_cursor_cache();
            if accessed_first {
                value.cache_field("s");
            }
            let expected = if accessed_first { 357 } else { 173 };
            assert_eq!(value.expression_memory(true), expected);
            value.cache_field("s");
            assert_eq!(value.expression_memory(true), expected);
            for copy in [
                value.clone(),
                value.native_copy(),
                super::super::storage::decode(&super::super::storage::serialize(&value).unwrap())
                    .unwrap(),
            ] {
                assert_eq!(copy.expression_memory(true), expected);
                assert_eq!(copy.cursor_bytes(), 357 - 16);
            }
        }
    }

    #[test]
    fn expression_allocation_matches_captured_reference_values_and_survives_storage() {
        for line in include_str!("../tests/fixtures/array_expression_memory.tsv").lines() {
            if line.starts_with('#') {
                continue;
            }
            let columns: Vec<_> = line.split('\t').collect();
            let bytes = columns[0]
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect::<Vec<_>>();
            let root = Value::from_document(crate::codec::decode(&bytes).unwrap()).unwrap();
            let Data::Array(values) = root.get("v").unwrap().data() else {
                panic!("memory fixture contains one array element");
            };
            let value = &values[0];
            let expected = columns[1..]
                .iter()
                .map(|v| v.parse::<usize>().unwrap())
                .collect::<Vec<_>>();
            for native in [false, true] {
                let value = if native {
                    value.native_copy()
                } else {
                    value.clone()
                };
                for restored in [false, true] {
                    let value = if restored {
                        super::super::storage::decode(
                            &super::super::storage::serialize(&value).unwrap(),
                        )
                        .unwrap()
                    } else {
                        value.clone()
                    };
                    assert_eq!(value.expression_memory(true), expected[0], "{line}");
                    assert_eq!(
                        value.expression_memory(false),
                        expected[if native { 2 } else { 1 }],
                        "{line}"
                    );
                }
            }
        }
    }
}
