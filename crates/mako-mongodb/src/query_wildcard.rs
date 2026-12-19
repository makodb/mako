//! A wildcard plan binds the physical path column to the queried field.
//! Only predicates that require a matching indexed field may introduce a scan.
use super::{Comparison, Condition, Expression, Query};
use crate::{
    error::{Error, Result},
    identifier_index::Tree,
    index_bounds::{Bounds, Endpoint},
    ordered_key::encode,
    secondary_scan::Index,
    wildcard::Pattern,
};
use bson::{Bson, Document, FieldName, FieldPath};
use std::collections::BTreeSet;

#[derive(Clone)]
pub(crate) struct Access {
    pub catalog: Document,
    pub position: usize,
    pub paths: Bounds,
    pub broad: bool,
    pub alternatives: Vec<crate::secondary_bounds::Plan>,
}

#[derive(Default)]
struct Candidate {
    fields: BTreeSet<FieldName>,
    descendants: bool,
}

#[derive(Default)]
struct Candidates {
    mismatched: bool,
    usable: Vec<Candidate>,
    referenced: BTreeSet<FieldName>,
}

pub(super) fn admissible(value: &Condition, mismatched: bool) -> bool {
    match value {
        Condition::Compare(Comparison::Eq | Comparison::Lte | Comparison::Gte, Bson::Null) => false,
        Condition::Compare(_, Bson::Array(a)) => a.is_empty(),
        Condition::Compare(_, Bson::Document(d)) => d.is_empty(),
        Condition::Compare(_, value) if mismatched && crate::compare::rank(value) == 15 => false,
        Condition::In(values) => values.iter().all(|v| admissible(v, mismatched)),
        Condition::Compare(..)
        | Condition::Regex(_)
        | Condition::Types(_)
        | Condition::Modulo(_)
        | Condition::Exists
        | Condition::Never => true,
        _ => false,
    }
}

impl Candidates {
    fn expression(&mut self, expr: &Expression, prefix: &[FieldName], pattern: &Pattern) {
        match expr {
            Expression::Field(parts, condition) => {
                let mut path = prefix.to_vec();
                path.extend_from_slice(parts);
                self.condition(condition, &path, pattern);
            }
            Expression::And(children) => {
                for child in children {
                    self.expression(child, prefix, pattern);
                }
            }
            Expression::Or(children) => {
                // Only use the union if every branch supplies an indexed path.
                let mut union = Candidate::default();
                let mut covered = true;
                for child in children {
                    let mut branch = Self {
                        mismatched: self.mismatched,
                        ..Default::default()
                    };
                    branch.expression(child, prefix, pattern);
                    self.referenced.extend(branch.referenced);
                    if let Some(candidate) = branch.usable.into_iter().next() {
                        union.fields.extend(candidate.fields);
                        union.descendants |= candidate.descendants;
                    } else {
                        covered = false;
                    }
                }
                if covered && !union.fields.is_empty() {
                    self.usable.push(union);
                }
            }
            _ => (),
        }
    }

    fn condition(&mut self, condition: &Condition, path: &[FieldName], pattern: &Pattern) {
        match condition {
            Condition::And(children) => {
                for child in children {
                    self.condition(child, path, pattern);
                }
            }
            Condition::ElemObject(child) => self.expression(child, path, pattern),
            Condition::ElemValue(child) => self.condition(child, path, pattern),
            Condition::Size(_) | Condition::Bits(_) => (),
            _ if !pattern.includes(path) => (),
            _ => {
                let field = path.join_names(".");
                self.referenced.insert(field.clone());
                if admissible(condition, self.mismatched) {
                    let descendants = match condition {
                        Condition::Exists => true,
                        Condition::Types(types) => types.matches_code(3) || types.matches_code(4),
                        Condition::Compare(op, Bson::Document(_)) => !matches!(op, Comparison::Eq),
                        _ => false,
                    };
                    self.usable.push(Candidate {
                        fields: BTreeSet::from([field]),
                        descendants,
                    });
                }
            }
        }
    }
}

fn path_value(path: &[u8]) -> Bson {
    match std::str::from_utf8(path) {
        Ok(value) => Bson::String(value.to_owned()),
        Err(_) => Bson::RawString(path.to_vec()),
    }
}

fn path_bounds(names: &BTreeSet<FieldName>, descendants: bool) -> Result<Bounds> {
    let mut bounds = Bounds::empty();
    for name in names {
        let path = name.as_bytes();
        bounds = bounds.union(Bounds::point(encode(&path_value(path))?));
        if descendants {
            let lower = path_value(&[path, b"."].concat());
            let upper = path_value(&[path, b"/"].concat());
            bounds = bounds.union(Bounds::range(
                Endpoint::new(encode(&lower)?, true),
                Endpoint::new(encode(&upper)?, false),
            ));
        }
    }
    Ok(bounds)
}

// A numeric component after an array can denote an array position or a
// literal field. Scan both paths and verify the original predicate on FETCH.
fn array_paths(
    tree: &mut Tree<'_, '_>,
    field: &FieldName,
) -> Result<(BTreeSet<FieldName>, BTreeSet<usize>)> {
    let mut paths = BTreeSet::new();
    let mut offsets = BTreeSet::new();
    for (i, part) in field.split('.').enumerate() {
        if i == 0 {
            paths.insert(part);
            continue;
        }
        let numeric = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let mut next = BTreeSet::new();
        for prefix in paths {
            if tree.wildcard_array(&prefix)? {
                offsets.insert(i - 1);
                if numeric {
                    next.insert(prefix.clone());
                }
            }
            next.insert(FieldName::from(
                [prefix.as_bytes(), b".", part.as_bytes()].concat(),
            ));
        }
        if next.len() > 256 {
            return Err(Error::new(
                291,
                "NoQueryExecutionPlans",
                "too many wildcard path alternatives",
            )
            .planning());
        }
        paths = next;
    }
    for path in &paths {
        if tree.wildcard_array(path)? {
            offsets.insert(field.split('.').count() - 1);
        }
    }
    Ok((paths, offsets))
}

impl Query {
    pub(crate) fn expand_wildcard(
        &self,
        index: Index,
        tree: &mut Tree<'_, '_>,
        hinted: bool,
    ) -> Result<Option<Index>> {
        let Some(pattern) = Pattern::new(&index.spec)? else {
            return Ok(Some(index));
        };
        let position = pattern.position;
        let mut candidates = Candidates {
            mismatched: !crate::collation::matches_index(&index.spec),
            ..Default::default()
        };
        candidates.expression(&self.root, &[], &pattern);
        candidates.usable.sort_by(|a, b| a.fields.cmp(&b.fields));
        let leading = position == 0 || self.secondary_index_bounds(&index, 0)?.bounds.is_some();
        let eligible = leading && self.permits_partial_index(&index.spec)?;
        candidates.usable.dedup_by(|a, b| a.fields == b.fields);
        let mut usable = candidates.usable.into_iter();
        let selected = usable.next();
        if !(eligible && (position != 0 || selected.is_some())) && !self.trivially_false() {
            if !hinted {
                return Ok(None);
            }
            let message = if candidates.referenced.len() == 1 {
                "$hint: refusing to build whole-index solution, because it's a wildcard index"
            } else {
                "No query solutions"
            };
            return Err(Error::new(291, "NoQueryExecutionPlans", message)
                .planned_paths(candidates.referenced.into_iter().collect()));
        }
        let prefix_alternative = position > 0 && selected.is_some();
        let mut alternatives = Vec::new();
        // Enumerate competing path assignments as scans of the same tree.
        // The regular prefix alone is also a candidate in compound indexes.
        for next in usable
            .map(Some)
            .chain(prefix_alternative.then_some(None))
            .take(63)
        {
            let alternative = Index {
                id: index.id,
                spec: index.spec.clone(),
                paths: None,
                wildcard: None,
            };
            if let Some(other) = bind(alternative, tree, position, next, false)? {
                alternatives.push(crate::secondary_bounds::Plan::new(&other, self)?);
            }
        }
        let Some(mut primary) = bind(index, tree, position, selected, hinted)? else {
            return Ok(None);
        };
        primary.wildcard.as_mut().unwrap().alternatives = alternatives;
        Ok(Some(primary))
    }
}

fn bind(
    mut index: Index,
    tree: &mut Tree<'_, '_>,
    position: usize,
    selected: Option<Candidate>,
    hinted: bool,
) -> Result<Option<Index>> {
    let key = index.spec.get_document("key").expect("normalized key");
    let prefix_only = selected.is_none();
    let selected = selected.unwrap_or_default();
    let name = selected
        .fields
        .first()
        .cloned()
        .unwrap_or_else(|| "$_value".into());
    let mut names = BTreeSet::new();
    let mut offsets = BTreeSet::new();
    for field in &selected.fields {
        let (paths, arrays) = array_paths(tree, field)?;
        names.extend(paths);
        offsets.extend(arrays);
    }
    let broad = prefix_only || selected.descendants || names.len() > 1;
    let paths = if prefix_only {
        Bounds::all()
    } else {
        path_bounds(&names, selected.descendants)?
    };
    let mut expanded = Document::new();
    for (i, (field, direction)) in key.iter().enumerate() {
        if i == position {
            expanded.insert("$_path", 1);
            expanded.insert(&name, direction.clone());
        } else {
            expanded.insert(field, direction.clone());
        }
    }
    if expanded.len() != key.len() + 1 {
        // Path-prefixed wildcard indexes may contain a regular ancestor.
        if hinted {
            return Err(Error::new(291, "NoQueryExecutionPlans", "No query solutions").planning());
        }
        return Ok(None);
    }
    let mut spec = index.spec.clone();
    spec.insert("key", expanded);
    let mut history = vec![BTreeSet::new(); key.len() + 1];
    history[position + 1] = offsets;
    index.paths = Some(history);
    index.wildcard = Some(Box::new(Access {
        catalog: std::mem::replace(&mut index.spec, spec),
        position,
        paths,
        broad,
        alternatives: Vec::new(),
    }));
    Ok(Some(index))
}
