//! Single-index predicate assignments retain each array-element scope until
//! compounding is decided. Competing assignments are separate trial candidates.
use super::{secondary::Scope, Condition, Expression, Query};
use crate::{error::Result, index_bounds::Bounds, secondary_scan::Index};
use std::collections::{BTreeMap, BTreeSet};

struct Leaf {
    field: usize,
    bounds: Bounds,
    scope: Option<Scope>,
}

struct Collector<'a> {
    names: Vec<&'a str>,
    paths: &'a [BTreeSet<usize>],
    leaves: Vec<Leaf>,
    seen: BTreeSet<(usize, Option<Vec<usize>>, Vec<u8>)>,
}

impl Query {
    /// Return the single-index family for conjunctions. General OR and index
    /// intersections have their own enumeration and execution requirements.
    pub(crate) fn secondary_assignments(&self, index: &Index) -> Result<Option<Vec<Vec<Bounds>>>> {
        let Some(paths) = &index.paths else {
            return Ok(None);
        };
        let key = index.spec.get_document("key").expect("normalized index");
        let mut collector = Collector {
            names: key.keys().map(String::as_str).collect(),
            paths,
            leaves: Vec::new(),
            seen: BTreeSet::new(),
        };
        let root = self.root.clone().normalize_membership()?.normalize();
        if !collector.expression(&root, "", &None, &mut Vec::new())? {
            return Ok(None);
        }
        let leading: Vec<_> = collector
            .leaves
            .iter()
            .enumerate()
            .filter_map(|(i, leaf)| (leaf.field == 0).then_some(i))
            .collect();
        if leading.is_empty() {
            return Ok(Some(vec![vec![Bounds::all(); key.len()]]));
        }
        let mut groups: Vec<Vec<usize>> = Vec::new();
        if paths[0].is_empty() {
            groups.push(leading);
        } else {
            let mut scoped: Vec<Vec<usize>> = Vec::new();
            let mut scope_groups = BTreeMap::new();
            for i in leading {
                let leaf = &collector.leaves[i];
                if let Some(scope) = &leaf.scope {
                    let group = *scope_groups.entry(&scope.identity).or_insert_with(|| {
                        scoped.push(Vec::new());
                        scoped.len() - 1
                    });
                    scoped[group].push(i);
                } else {
                    groups.push(vec![i]);
                }
            }
            for group in scoped {
                let scope = collector.leaves[group[0]]
                    .scope
                    .as_ref()
                    .expect("scoped group");
                if paths[0].iter().all(|p| *p < scope.length) {
                    groups.push(group);
                } else {
                    groups.extend(group.into_iter().map(|i| vec![i]));
                }
            }
        }
        let mut output = Vec::with_capacity(groups.len().min(64));
        // The pinned server caps indexed solutions at 64.
        for leading in groups.into_iter().take(64) {
            let mut used = BTreeMap::new();
            let mut fields = vec![Bounds::all(); key.len()];
            for i in leading {
                let leaf = &collector.leaves[i];
                let assigned = collector.assignable(leaf, &mut used);
                debug_assert!(assigned);
                fields[0] = fields[0].intersect(&leaf.bounds);
            }
            for (field, bounds) in fields.iter_mut().enumerate().skip(1) {
                for leaf in collector.leaves.iter().filter(|leaf| leaf.field == field) {
                    if collector.assignable(leaf, &mut used) {
                        *bounds = bounds.intersect(&leaf.bounds);
                    }
                }
            }
            output.push(fields);
        }
        Ok(Some(output))
    }
}

impl Collector<'_> {
    fn assignable(&self, leaf: &Leaf, used: &mut BTreeMap<String, Option<Scope>>) -> bool {
        for offset in &self.paths[leaf.field] {
            let prefix = self.names[leaf.field]
                .split('.')
                .take(offset + 1)
                .collect::<Vec<_>>()
                .join(".");
            if let Some(previous) = used.get(&prefix) {
                if previous.is_none() || previous != &leaf.scope {
                    return false;
                }
            } else {
                let scope = leaf
                    .scope
                    .as_ref()
                    .filter(|scope| *offset < scope.length)
                    .cloned();
                let stop = scope.is_none();
                used.insert(prefix, scope);
                if stop {
                    break;
                }
            }
        }
        true
    }

    fn expression(
        &mut self,
        value: &Expression,
        prefix: &str,
        scope: &Option<Scope>,
        location: &mut Vec<usize>,
    ) -> Result<bool> {
        match value {
            Expression::And(children) => {
                let mut ordered: Vec<_> = children.iter().enumerate().collect();
                ordered.sort_by_cached_key(|(_, child)| expression_order(child));
                for (i, child) in ordered {
                    location.push(i);
                    let supported = self.expression(child, prefix, scope, location)?;
                    location.pop();
                    if !supported {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Expression::Field(parts, condition) => {
                let path = if prefix.is_empty() {
                    parts.join(".")
                } else {
                    format!("{prefix}.{}", parts.join("."))
                };
                location.push(0);
                let result = self.condition(condition, &path, parts.len(), scope, location);
                location.pop();
                result
            }
            Expression::Or(_) | Expression::Always(false) => Ok(false),
            _ => Ok(true),
        }
    }

    fn condition(
        &mut self,
        value: &Condition,
        path: &str,
        length: usize,
        scope: &Option<Scope>,
        location: &mut Vec<usize>,
    ) -> Result<bool> {
        match value {
            Condition::And(children) => {
                let mut ordered: Vec<_> = children.iter().enumerate().collect();
                ordered.sort_by_key(|(_, child)| condition_order(child));
                for (i, child) in ordered {
                    location.push(i);
                    let supported = self.condition(child, path, length, scope, location)?;
                    location.pop();
                    if !supported {
                        return Ok(false);
                    }
                }
            }
            Condition::ElemObject(child) => {
                let scope = Some(Scope {
                    identity: location.clone(),
                    length,
                });
                location.push(0);
                let result = self.expression(&child.clone().normalize(), path, &scope, location);
                location.pop();
                return result;
            }
            _ => {
                let Some(field) = self.names.iter().position(|name| *name == path) else {
                    return Ok(true);
                };
                let multikey = self.paths[field]
                    .iter()
                    .any(|p| scope.as_ref().is_none_or(|scope| *p >= scope.length));
                if let Some(bounds) = super::bounds::secondary_condition(value, multikey)? {
                    if let Some(identity) = predicate_identity(value)? {
                        if !self.seen.insert((
                            field,
                            scope.as_ref().map(|scope| scope.identity.clone()),
                            identity,
                        )) {
                            return Ok(true);
                        }
                    }
                    self.leaves.push(Leaf {
                        field,
                        bounds,
                        scope: scope.clone(),
                    });
                }
            }
        }
        Ok(true)
    }
}

// Only identities whose complete operands are represented may coalesce.
// Equal bounds alone do not imply equal predicates (for example two regexes).
fn predicate_identity(value: &Condition) -> Result<Option<Vec<u8>>> {
    let mut key = vec![condition_order(value)];
    match value {
        Condition::Compare(_, operand) => key.extend(crate::ordered_key::encode(operand)?),
        Condition::Exists | Condition::Never => (),
        Condition::Types(types) => key.extend(
            (1..=19)
                .chain([127, 255])
                .filter(|code| types.matches_code(*code)),
        ),
        Condition::Not(child) => {
            let Some(child) = predicate_identity(child)? else {
                return Ok(None);
            };
            key.extend(child);
        }
        Condition::In(children) => {
            let mut parts = BTreeSet::new();
            for child in children {
                let Some(identity) = predicate_identity(child)? else {
                    return Ok(None);
                };
                parts.insert(identity);
            }
            for part in parts {
                key.extend((part.len() as u64).to_le_bytes());
                key.extend(part);
            }
        }
        _ => return Ok(None),
    }
    Ok(Some(key))
}

fn condition_order(value: &Condition) -> u8 {
    match value {
        Condition::Not(_) => 18,
        Condition::Never => 24,
        _ => value.position_order(),
    }
}

fn expression_order(value: &Expression) -> (u8, String) {
    match value {
        Expression::Field(path, condition) => (condition_order(condition), path.join(".")),
        Expression::And(_) => (0, String::new()),
        Expression::Or(_) => (1, String::new()),
        Expression::Nor(_) => (19, String::new()),
        Expression::Computed(_) => (23, String::new()),
        Expression::Always(value) => (if *value { 25 } else { 24 }, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{index_bounds::Endpoint, storage::Store};
    use bson::{doc, Bson};

    fn expected(value: &Bson) -> Vec<Bounds> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|field| {
                field
                    .as_array()
                    .unwrap()
                    .iter()
                    .fold(Bounds::empty(), |bounds, interval| {
                        let interval = interval.as_array().unwrap();
                        let lower = interval[0].as_document().unwrap();
                        let upper = interval[1].as_document().unwrap();
                        let left = lower.get("value").unwrap();
                        let right = upper.get("value").unwrap();
                        let range = if matches!(left, Bson::Double(n) if n.is_nan())
                            && matches!(right, Bson::Double(n) if *n == f64::INFINITY)
                        {
                            super::super::bounds::type_bounds(10)
                        } else {
                            Bounds::range(
                                Endpoint::new(
                                    crate::ordered_key::encode(left).unwrap(),
                                    lower.get_bool("inclusive").unwrap(),
                                ),
                                Endpoint::new(
                                    crate::ordered_key::encode(right).unwrap(),
                                    upper.get_bool("inclusive").unwrap(),
                                ),
                            )
                        };
                        bounds.union(range)
                    })
            })
            .collect()
    }

    #[test]
    fn single_index_assignments_match_pinned_reference() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut previous = None;
        for (number, line) in include_str!("../tests/fixtures/secondary_assignments.hex")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let bytes: Vec<_> = (0..line.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                .collect();
            let case = crate::codec::decode(&bytes).unwrap();
            let group = case.get_i32("group").unwrap();
            let collection = format!("group{group}");
            if previous != Some(group) {
                for document in case.get_array("documents").unwrap() {
                    store
                        .transaction(&mut worker, |tx| {
                            tx.insert("assignments", &collection, document.as_document().unwrap())
                        })
                        .unwrap();
                }
                let definition = crate::index_spec::normalize(
                    &doc! {"key":case.get_document("pattern").unwrap().clone(),"name":"candidate"},
                )
                .unwrap();
                store
                    .create_indexes(&mut worker, "assignments", &collection, &[definition])
                    .unwrap();
                previous = Some(group);
            }
            store
                .transaction(&mut worker, |tx| {
                    let index = tx
                        .resolve_secondary_hint(
                            "assignments",
                            &collection,
                            &Bson::String("candidate".into()),
                        )?
                        .unwrap();
                    let query = Query::parse(case.get_document("query").unwrap())?;
                    let mut actual = query
                        .secondary_assignments(&index)?
                        .expect("conjunction assignments");
                    let expected: Vec<_> = case
                        .get_array("assignments")
                        .unwrap()
                        .iter()
                        .map(expected)
                        .collect();
                    assert_eq!(
                        actual.len(),
                        expected.len(),
                        "case {number}: {:?}; actual {actual:?}; expected {expected:?}",
                        case.get_document("query")
                    );
                    for fields in expected {
                        let position = actual
                            .iter()
                            .position(|value| value == &fields)
                            .unwrap_or_else(|| {
                                panic!(
                                    "case {number}: {:?}; missing {fields:?}; actual {actual:?}",
                                    case.get_document("query")
                                )
                            });
                        actual.remove(position);
                    }
                    Ok(())
                })
                .unwrap();
        }
    }
}
