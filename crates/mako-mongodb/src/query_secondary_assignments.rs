//! Single-index predicate assignments retain each array-element scope until
//! compounding is decided. Competing assignments are separate trial candidates.
use super::{secondary::Scope, Condition, Expression, Query};
use crate::{error::Result, index_bounds::Bounds, secondary_scan::Index};
use bson::FieldPath;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

struct Leaf {
    field: usize,
    bounds: Bounds,
    scope: Option<Scope>,
    predicate: Condition,
    location: Vec<usize>,
}

pub(super) struct Assignment {
    pub fields: Vec<Bounds>,
    pub predicates: Vec<Vec<Condition>>,
    root: Arc<Expression>,
    selected: BTreeMap<Vec<usize>, usize>,
}

impl Assignment {
    pub fn filter(&self) -> Query {
        super::secondary_filter::assigned(&self.root, &self.selected)
    }
}

struct Collector<'a> {
    names: Vec<&'a bson::FieldName>,
    paths: &'a [BTreeSet<usize>],
    sparse: bool,
    hashed: Option<usize>,
    leaves: Vec<Leaf>,
    seen: BTreeSet<(usize, Option<Vec<usize>>, Vec<u8>)>,
}

impl Query {
    /// Return the single-index family for conjunctions. General OR and index
    /// intersections have their own enumeration and execution requirements.
    pub(crate) fn secondary_assignments(&self, index: &Index) -> Result<Option<Vec<Vec<Bounds>>>> {
        Ok(self
            .secondary_assignment_details(index)?
            .map(|assignments| {
                assignments
                    .into_iter()
                    .map(|assignment| assignment.fields)
                    .collect()
            }))
    }

    pub(super) fn secondary_assignment_details(
        &self,
        index: &Index,
    ) -> Result<Option<Vec<Assignment>>> {
        if !crate::collation::matches_index(&index.spec)
            || index.wildcard.is_some()
            || crate::geo::index::geographic(&index.spec)
            || crate::text_search::catalog::is_text(&index.spec)
            || !self.permits_partial_index(&index.spec)?
        {
            return Ok(None);
        }
        let Some(paths) = &index.paths else {
            return Ok(None);
        };
        let key = index.spec.get_document("key").expect("normalized index");
        let mut collector = Collector {
            names: key.keys().collect(),
            paths,
            sparse: index.spec.get_bool("sparse").unwrap_or(false),
            hashed: key
                .values()
                .position(|kind| kind.as_str() == Some("hashed")),
            leaves: Vec::new(),
            seen: BTreeSet::new(),
        };
        let root = Arc::new(self.root.clone().normalize_membership()?.normalize());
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
            return Ok(Some(vec![Assignment {
                fields: vec![Bounds::all(); key.len()],
                predicates: vec![Vec::new(); key.len()],
                root,
                selected: BTreeMap::new(),
            }]));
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
            let mut predicates = vec![Vec::new(); key.len()];
            let mut selected = BTreeMap::new();
            for i in leading {
                let leaf = &collector.leaves[i];
                let assigned = collector.assignable(leaf, &mut used);
                debug_assert!(assigned);
                fields[0] = fields[0].intersect(&leaf.bounds);
                predicates[0].push(leaf.predicate.clone());
                selected.insert(leaf.location.clone(), 0);
            }
            for (field, bounds) in fields.iter_mut().enumerate().skip(1) {
                for leaf in collector.leaves.iter().filter(|leaf| leaf.field == field) {
                    if collector.assignable(leaf, &mut used) {
                        *bounds = bounds.intersect(&leaf.bounds);
                        predicates[field].push(leaf.predicate.clone());
                        selected.insert(leaf.location.clone(), field);
                    }
                }
            }
            output.push(Assignment {
                fields,
                predicates,
                root: root.clone(),
                selected,
            });
        }
        Ok(Some(output))
    }
}

impl Collector<'_> {
    fn assignable(&self, leaf: &Leaf, used: &mut BTreeMap<bson::FieldName, Option<Scope>>) -> bool {
        for offset in &self.paths[leaf.field] {
            let prefix = self.names[leaf.field]
                .split('.')
                .take(offset + 1)
                .collect::<Vec<_>>()
                .join_names(".");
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
        prefix: impl AsRef<[u8]>,
        scope: &Option<Scope>,
        location: &mut Vec<usize>,
    ) -> Result<bool> {
        let prefix = prefix.as_ref();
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
                    parts.join_names(".")
                } else {
                    bson::FieldName::from([prefix, b".", parts.join_names(".").as_bytes()].concat())
                };
                location.push(0);
                let result = self.condition(condition, &path, parts.len(), scope, location);
                location.pop();
                result
            }
            // The scalar bound from an expression still requires FETCH.
            // Use the general interval builder instead of treating this as
            // a type-bracketed field predicate or an unbounded assignment.
            Expression::Computed(expr) if !self.sparse && prefix.is_empty() => {
                if let Some((path, _, _)) = expr.index_comparison() {
                    let name = path.join_names(".");
                    if let Some(i) = self.names.iter().position(|n| **n == name) {
                        if self.paths[i].is_empty() && self.hashed != Some(i) {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
            Expression::Or(_) | Expression::Always(false) => Ok(false),
            _ => Ok(true),
        }
    }

    fn condition(
        &mut self,
        value: &Condition,
        path: impl AsRef<[u8]>,
        length: usize,
        scope: &Option<Scope>,
        location: &mut Vec<usize>,
    ) -> Result<bool> {
        let path = path.as_ref();
        match value {
            Condition::And(children) => {
                let mut ordered: Vec<_> = children.iter().enumerate().collect();
                ordered.sort_by_cached_key(|(_, child)| condition_shape(child, ""));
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
                let Some(field) = self.names.iter().position(|name| name.as_bytes() == path) else {
                    return Ok(true);
                };
                if super::secondary::positional_fetch(value, path, scope.is_some()) {
                    return Ok(true);
                }
                let multikey = self.paths[field]
                    .iter()
                    .any(|p| scope.as_ref().is_none_or(|scope| *p >= scope.length));
                let bounds = if self.hashed == Some(field) {
                    super::secondary::hashed_condition(value, self.sparse)?
                } else {
                    super::bounds::secondary_index_condition(value, multikey, self.sparse)?
                };
                if let Some(bounds) = bounds {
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
                        predicate: value.clone(),
                        location: location.clone(),
                    });
                }
            }
        }
        Ok(true)
    }
}

// Only identities whose complete operands are represented may coalesce.
// Equal bounds alone do not imply equal predicates (for example two regexes).
pub(super) fn predicate_identity(value: &Condition) -> Result<Option<Vec<u8>>> {
    let mut key = vec![condition_order(value)];
    match value {
        Condition::Compare(_, operand) | Condition::Internal(_, operand) => {
            key.extend(crate::collation::key(operand)?)
        }
        Condition::Exists | Condition::Never => (),
        Condition::Regex(regex) => key.extend(regex.predicate_identity()),
        Condition::Modulo(modulo) => key.extend(modulo.predicate_identity()),
        Condition::Geo(predicate) => key.extend(crate::codec::encode(&predicate.source)?),
        Condition::Near(near) => key.extend(crate::codec::encode(&near.source)?),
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

pub(super) fn condition_order(value: &Condition) -> u8 {
    match value {
        Condition::Not(_) => 18,
        Condition::Never => 24,
        _ => value.position_order(),
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Shape(u8, bson::FieldName, Vec<Shape>);

// Canonical comparison includes the sorted child shapes after operator and
// path. Literal operands do not order otherwise equal match-expression nodes.
pub(super) fn expression_order(value: &Expression) -> Shape {
    let operator = match value {
        Expression::Field(path, condition) => {
            return condition_shape(condition, path.join_names("."))
        }
        Expression::And(_) => 0,
        Expression::Or(_) => 1,
        Expression::Nor(_) => 19,
        Expression::Computed(_) => 23,
        Expression::Schema(_) => 44,
        Expression::Text(_) => 25,
        Expression::Where(_) => 26,
        Expression::Always(value) => {
            if *value {
                25
            } else {
                24
            }
        }
    };
    let mut children = match value {
        Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
            children.iter().map(expression_order).collect()
        }
        _ => Vec::new(),
    };
    children.sort();
    Shape(operator, bson::FieldName::default(), children)
}

pub(super) fn condition_shape(value: &Condition, path: impl AsRef<[u8]>) -> Shape {
    let path = path.as_ref();
    let mut children = match value {
        Condition::And(children) => children
            .iter()
            .map(|child| condition_shape(child, path))
            .collect(),
        Condition::Not(child) => vec![condition_shape(child, path)],
        Condition::ElemObject(child) => vec![expression_order(&child.clone().normalize())],
        Condition::ElemValue(child) => match child.as_ref() {
            Condition::And(children) => children
                .iter()
                .map(|child| condition_shape(child, ""))
                .collect(),
            child => vec![condition_shape(child, "")],
        },
        _ => Vec::new(),
    };
    children.sort();
    Shape(
        condition_order(value),
        if matches!(value, Condition::And(_) | Condition::Not(_)) {
            bson::FieldName::default()
        } else {
            bson::FieldName::from(path)
        },
        children,
    )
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
            .map(|bounds| crate::secondary_type_bounds::normalize(bounds).unwrap())
            .collect()
    }

    #[test]
    fn single_index_assignments_match_pinned_reference() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let mut worker = store.attach_worker().unwrap();
        let mut previous = None;
        for (number, line) in crate::test_fixture("secondary_assignments.hex")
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
                            false,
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
