//! Match expressions see the BSON representation of a pipeline document. Missing
//! slots disappear there; the original row keeps them for downstream expressions.
use super::{memory::Budget, Data, Value};
use std::collections::{HashMap, HashSet};

impl Value {
    /// Index planning walks serialized constant values while comparing filter
    /// trees. Populate their BSON field caches once per shared container.
    pub fn cache_constant_fields(&self) {
        let mut visited = HashSet::new();
        let mut pending = vec![self];
        while let Some(value) = pending.pop() {
            if !visited.insert(value.identity()) {
                continue;
            }
            value.0.budget.enable();
            match value.data() {
                Data::Array(values) => pending.extend(values),
                Data::Object { fields, .. } => {
                    for (index, (name, child)) in fields.iter().enumerate() {
                        value.0.budget.cache(index, name);
                        pending.push(child);
                    }
                }
                Data::Missing | Data::Scalar(_) => (),
            }
        }
    }

    /// The query planner parses serialized constants from BSON again. Rebuild
    /// their container backing without expanding repeated shared subtrees.
    pub fn reparsed_constant(&self) -> Self {
        let mut copies: HashMap<usize, Value> = HashMap::new();
        let mut pending = vec![(self, false)];
        while let Some((value, visited)) = pending.pop() {
            if copies.contains_key(&value.identity()) {
                continue;
            }
            let children = match value.data() {
                Data::Missing | Data::Scalar(_) => {
                    copies.insert(value.identity(), value.clone());
                    continue;
                }
                Data::Array(values) => values.iter().collect::<Vec<_>>(),
                Data::Object { fields, .. } => fields.iter().map(|(_, value)| value).collect(),
            };
            if !visited {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|value| (value, false)));
                continue;
            }
            let copy = match value.data() {
                Data::Array(values) => Value::array_with_source(
                    values
                        .iter()
                        .filter(|value| !value.is_missing())
                        .map(|value| copies[&value.identity()].clone())
                        .collect(),
                    true,
                ),
                Data::Object { fields, .. } => Value::build_object(
                    fields
                        .iter()
                        .map(|(name, value)| (name.clone(), copies[&value.identity()].clone()))
                        .collect(),
                    Budget::bson(true),
                ),
                Data::Missing | Data::Scalar(_) => unreachable!(),
            };
            copies.insert(value.identity(), copy);
        }
        copies.remove(&self.identity()).unwrap()
    }

    pub fn without_missing_slots(&self) -> Self {
        if !self.has_missing_slots() {
            return self.clone();
        }
        let mut copies: HashMap<usize, Value> = HashMap::new();
        let mut pending = vec![(self, false)];
        while let Some((value, visited)) = pending.pop() {
            if copies.contains_key(&value.identity()) {
                continue;
            }
            if !value.has_missing_slots() || value.is_missing() {
                copies.insert(value.identity(), value.clone());
                continue;
            }
            let children = match value.data() {
                Data::Array(values) => values.iter().collect::<Vec<_>>(),
                Data::Object { fields, .. } => fields.iter().map(|(_, value)| value).collect(),
                Data::Missing | Data::Scalar(_) => unreachable!(),
            };
            if !visited {
                pending.push((value, true));
                pending.extend(children.into_iter().map(|value| (value, false)));
                continue;
            }
            let copy = match value.data() {
                Data::Array(values) => Value::array(
                    values
                        .iter()
                        .filter(|value| !value.is_missing())
                        .map(|value| copies[&value.identity()].clone())
                        .collect(),
                ),
                Data::Object { fields, .. } => Value::build_object(
                    fields
                        .iter()
                        .map(|(name, value)| (name.clone(), copies[&value.identity()].clone()))
                        .collect(),
                    value.0.budget.clone(),
                ),
                Data::Missing | Data::Scalar(_) => unreachable!(),
            };
            copies.insert(value.identity(), copy);
        }
        copies.remove(&self.identity()).unwrap()
    }
}
