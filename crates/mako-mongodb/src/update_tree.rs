//! Recursive plans for dynamic array paths. Leaves reference parsed mutations;
//! merging plans shares unaffected branches and never clones BSON operands.
use super::{array_identifier, conflict, missing_position, path_order, Execution};
use crate::error::{Error, Result};
use bson::{Bson, Document, FieldPath};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
pub(super) enum Node {
    Leaf(Option<usize>),
    Object(BTreeMap<bson::FieldName, Arc<Node>>),
    Array(BTreeMap<bson::FieldName, Arc<Node>>),
}

impl Node {
    pub fn object() -> Self {
        Self::Object(BTreeMap::new())
    }

    pub fn insert(&mut self, path: &[bson::FieldName], mutation: Option<usize>) -> Result<()> {
        self.insert_at(path, 0, mutation)
    }

    fn insert_at(
        &mut self,
        full: &[bson::FieldName],
        depth: usize,
        mutation: Option<usize>,
    ) -> Result<()> {
        let path = &full[depth..];
        let collision = |through| {
            let mut message = b"Updating the path '".to_vec();
            message.extend_from_slice(full.join_names(".").as_bytes());
            message.extend_from_slice(b"' would create a conflict at '");
            message.extend_from_slice(full[..through].join_names(".").as_bytes());
            message.push(b'\'');
            Error::from_bytes(40, "ConflictingUpdateOperators", message)
        };
        let array = matches!(self, Self::Array(_));
        let children = match self {
            Self::Object(children) | Self::Array(children) => children,
            Self::Leaf(_) => return Err(collision(depth)),
        };
        if array != array_identifier(&path[0]) {
            return Err(collision(depth));
        }
        if path.len() == 1 {
            if children.contains_key(&path[0]) {
                return Err(collision(depth + 1));
            }
            children.insert(path[0].clone(), Arc::new(Self::Leaf(mutation)));
            return Ok(());
        }
        let child = children.entry(path[0].clone()).or_insert_with(|| {
            Arc::new(if array_identifier(&path[1]) {
                Self::Array(BTreeMap::new())
            } else {
                Self::object()
            })
        });
        Arc::get_mut(child)
            .expect("parsed tree is not shared yet")
            .insert_at(full, depth + 1, mutation)
    }

    fn merge(left: &Arc<Self>, right: &Arc<Self>) -> Result<Arc<Self>> {
        let (left_children, right_children, array) = match (&**left, &**right) {
            (Self::Object(left), Self::Object(right)) => (left, right, false),
            (Self::Array(left), Self::Array(right)) => (left, right, true),
            _ => return Err(conflict()),
        };
        let mut children = left_children.clone();
        for (name, right) in right_children {
            let child = match children.get(name) {
                Some(left) => Self::merge(left, right)?,
                None => right.clone(),
            };
            children.insert(name.clone(), child);
        }
        Ok(Arc::new(if array {
            Self::Array(children)
        } else {
            Self::Object(children)
        }))
    }

    pub fn apply(
        &self,
        path: &mut Vec<bson::FieldName>,
        execution: &mut Execution<'_>,
    ) -> Result<()> {
        match self {
            Self::Leaf(Some(index)) => {
                let mutations = execution.mutations;
                execution.execute(path, &mutations[*index].action)
            }
            // Rename reserves its source, but executes at the destination.
            Self::Leaf(None) => Ok(()),
            Self::Object(children) => {
                let mut ordered = Vec::with_capacity(children.len());
                for (name, child) in children {
                    let name = if name == "$" {
                        execution.position.as_ref().ok_or_else(missing_position)?
                    } else {
                        name
                    };
                    ordered.push((name.clone(), child.clone()));
                }
                ordered.sort_by(|left, right| {
                    path_order(
                        std::slice::from_ref(&left.0),
                        std::slice::from_ref(&right.0),
                    )
                });
                let mut index = 0;
                while index < ordered.len() {
                    let (name, mut child) = ordered[index].clone();
                    index += 1;
                    while index < ordered.len() && ordered[index].0 == name {
                        child = Self::merge(&child, &ordered[index].1)?;
                        index += 1;
                    }
                    path.push(name);
                    child.apply(path, execution)?;
                    path.pop();
                }
                Ok(())
            }
            Self::Array(children) => {
                // Read selections from the preimage. Later mutations in the
                // same array must not change another filter's membership.
                let original = execution.old;
                let values = lookup(original, path)
                    .and_then(Bson::as_array)
                    .ok_or_else(|| {
                        Error::bad_value("array update path must exist and contain an array")
                    })?;
                // MongoDB evaluates all filter matches before applying array
                // children. A later match error must not consume earlier clock
                // ticks. Two passes keep selection memory independent of the
                // array length and the number of matching filter combinations.
                for value in values {
                    for identifier in children.keys() {
                        let identifier = &identifier.as_bytes()[2..identifier.len() - 1];
                        if !identifier.is_empty() {
                            execution.filters[identifier].matches(value)?;
                        }
                    }
                }
                let mut matches = 0;
                for (index, value) in values.iter().enumerate() {
                    let mut selected = None;
                    for (identifier, child) in children {
                        let identifier = &identifier.as_bytes()[2..identifier.len() - 1];
                        if identifier.is_empty() || execution.filters[identifier].matches(value)? {
                            selected = Some(match selected {
                                None => child.clone(),
                                Some(previous) => Self::merge(&previous, child)?,
                            });
                        }
                    }
                    if let Some(child) = selected {
                        matches += 1;
                        if matches == 2 {
                            if let Some(trace) = &mut execution.trace {
                                trace.multiple(path);
                            }
                        }
                        path.push(index.to_string().into());
                        child.apply(path, execution)?;
                        path.pop();
                    }
                }
                Ok(())
            }
        }
    }
}

pub(super) fn lookup<'a>(document: &'a Document, path: &[bson::FieldName]) -> Option<&'a Bson> {
    let mut value = document.get(&path[0])?;
    for part in &path[1..] {
        value = match value {
            Bson::Document(document) => document.get(part)?,
            Bson::Array(values) if part.bytes().all(|byte| byte.is_ascii_digit()) => {
                values.get(part.parse::<u32>().ok()? as usize)?
            }
            _ => return None,
        };
    }
    Some(value)
}
