//! Secondary bounds retain the identity of the innermost object elemMatch.
//! Separate clauses with equal paths do not identify the same array element.
use super::{Condition, Expression, Query};
use crate::{error::Result, index_bounds::Bounds, index_key::positional_path};
use bson::FieldPath;
use std::collections::BTreeSet;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    pub identity: Vec<usize>,
    // The reference enumerator measures the elemMatch node's own path, which
    // is relative to an enclosing elemMatch. Nested clauses can consequently
    // retain more fetch predicates than a single dotted elemMatch clause.
    pub length: usize,
}

#[derive(Default)]
pub(crate) struct FieldBounds {
    pub bounds: Option<Bounds>,
    pub scope: Option<Scope>,
}

impl Query {
    /// Exact numeric intervals survive a locale mismatch. String, object and
    /// array predicates may instead require fetching the original document.
    pub(crate) fn collation_independent(&self) -> bool {
        fn check(expr: &Expression) -> bool {
            match expr {
                Expression::And(nodes) | Expression::Or(nodes) => nodes.iter().all(check),
                Expression::Field(_, condition) => independent(condition),
                Expression::Always(_) => true,
                _ => false,
            }
        }
        check(&self.root)
    }

    pub(crate) fn usable_ordering(&self, spec: &bson::Document) -> bool {
        crate::collation::matches_index(spec)
            || (!spec.contains_key("partialFilterExpression")
                && self.collation_independent()
                && spec.get_document("key").is_ok_and(|key| {
                    key.iter()
                        .all(|(name, value)| !name.ends_with("$**") && value.as_str().is_none())
                }))
    }

    /// A standalone regex has no useful string bounds on an ICU index.
    /// Explicit hints can still choose a path scan with a FETCH filter.
    pub(crate) fn regex_needs_binary_index(&self, spec: &bson::Document) -> bool {
        spec.contains_key("collation") && self.standalone_regex()
    }

    pub(super) fn standalone_regex(&self) -> bool {
        fn regex(value: &Condition) -> bool {
            match value {
                Condition::And(children) => children.len() == 1 && regex(&children[0]),
                Condition::Regex(_) => true,
                _ => false,
            }
        }
        fn standalone(expr: &Expression) -> bool {
            match expr {
                Expression::And(children) => children.len() == 1 && standalone(&children[0]),
                Expression::Field(_, value) => regex(value),
                _ => false,
            }
        }
        standalone(&self.root)
    }

    /// The proximity planner can assign a nonleading geographic key only
    /// if a predicate can use the first key of the same index.
    pub(crate) fn proximity_prefix(&self, spec: &bson::Document) -> Result<bool> {
        let (field, direction) = spec.get_document("key").unwrap().iter().next().unwrap();
        let (path, _) = self.near().expect("proximity query");
        if *field == path.join_names(".") {
            return Ok(true);
        }
        if crate::geo::index::geographic_direction(direction) {
            return Ok(self
                .geographic_predicate()
                .is_some_and(|(path, predicate)| {
                    *field == path.join_names(".") && predicate.supports(direction)
                }));
        }
        let context = Context {
            field,
            same_order: crate::collation::matches_index(spec),
            arrays: None,
            sparse: true,
            hashed: false,
        };
        Ok(context
            .expression(&self.root, "", &None, &mut Vec::new())?
            .bounds
            .is_some())
    }

    // An affirmative field predicate in a conjunction establishes the
    // presence of a location. A negated or disjunctive predicate cannot
    // justify scanning a sparse geographic index by itself.
    pub(crate) fn geographic_predicate(
        &self,
    ) -> Option<(&[bson::FieldName], &crate::geo::Predicate)> {
        fn predicate(value: &Condition) -> Option<&crate::geo::Predicate> {
            match value {
                Condition::Geo(p) => Some(p),
                Condition::And(children) => children.iter().find_map(predicate),
                _ => None,
            }
        }
        fn find(expr: &Expression) -> Option<(&[bson::FieldName], &crate::geo::Predicate)> {
            match expr {
                Expression::And(children) => children.iter().find_map(find),
                Expression::Field(path, condition) => Some((path, predicate(condition)?)),
                _ => None,
            }
        }
        find(&self.root)
    }

    pub fn distinct_disjuncts(&self) -> Result<Option<Vec<Query>>> {
        let root = self.root.clone().normalize_membership()?;
        let Expression::Or(children) = root else {
            return Ok(None);
        };
        Ok(Some(
            children
                .into_iter()
                .map(|root| Query {
                    root,
                    literal_id: false,
                    classic_group: self.classic_group,
                })
                .collect(),
        ))
    }

    /// Counting matching null keys can be exact without reconstructing a
    /// document. A covered distinct plan must also preserve missing fields,
    /// so null predicates still require FETCH.
    pub fn distinct_secondary_exact(
        &self,
        plan: &crate::secondary_bounds::Plan,
        index: &crate::secondary_scan::Index,
    ) -> Result<bool> {
        self.secondary_exact(plan, index, false)
    }

    pub fn count_secondary_exact(
        &self,
        plan: &crate::secondary_bounds::Plan,
        index: &crate::secondary_scan::Index,
    ) -> Result<bool> {
        self.secondary_exact(plan, index, true)
    }

    fn secondary_exact(
        &self,
        plan: &crate::secondary_bounds::Plan,
        index: &crate::secondary_scan::Index,
        count: bool,
    ) -> Result<bool> {
        if !(crate::collation::matches_index(&index.spec)
            || count && self.usable_ordering(&index.spec))
            || index.wildcard.as_ref().is_some_and(|access| access.broad)
        {
            return Ok(false);
        }
        fn condition_exact(value: &Condition, multikey: bool, count: bool) -> bool {
            match value {
                Condition::And(children) | Condition::In(children) => children
                    .iter()
                    .all(|value| condition_exact(value, multikey, count)),
                Condition::Not(_) if multikey => false,
                Condition::Compare(super::Comparison::Eq, bson::Bson::Null) if count => true,
                Condition::Compare(operator, value @ (bson::Bson::MinKey | bson::Bson::MaxKey))
                    if multikey =>
                {
                    matches!(
                        (operator, value),
                        (super::Comparison::Gte, bson::Bson::MinKey)
                            | (super::Comparison::Lte, bson::Bson::MaxKey)
                    )
                }
                _ => super::bounds::count_condition_exact(value),
            }
        }
        fn exact(
            value: &Expression,
            plan: &crate::secondary_bounds::Plan,
            index: &crate::secondary_scan::Index,
            count: bool,
        ) -> Result<bool> {
            Ok(match value {
                Expression::Always(true) => true,
                Expression::And(children) => {
                    for child in children {
                        if !exact(child, plan, index, count)? {
                            return Ok(false);
                        }
                    }
                    true
                }
                Expression::Field(path, condition) => {
                    if let (Some((i, field)), Some(bounds)) = (
                        plan.components
                            .iter()
                            .enumerate()
                            .find(|(_, field)| field.name == path.join_names(".")),
                        super::bounds::secondary_condition(condition, false)?,
                    ) {
                        let multikey = index
                            .paths
                            .as_ref()
                            .is_none_or(|paths| !paths[i].is_empty());
                        !field.hashed
                            && !positional_fetch(condition, field.name.as_bytes(), false)
                            && condition_exact(condition, multikey, count)
                            && field.logical.intersect(&bounds) == field.logical
                    } else {
                        false
                    }
                }
                _ => false,
            })
        }
        if !plan.components.is_empty() && self.secondary_index_bounds(index, 0)?.bounds.is_none() {
            return Ok(self.match_all());
        }
        exact(&self.root, plan, index, count)
    }

    pub(crate) fn secondary_residual(&self, plan: &crate::secondary_bounds::Plan) -> Result<Query> {
        fn exact(value: &Condition) -> bool {
            match value {
                // A bounded non-multikey bucket comparison is exact if
                // missing and null (one key on disk) give the same result.
                Condition::Internal(op, value) => {
                    let rank = crate::compare::rank(value);
                    op.accepts(0.cmp(&rank)) == op.accepts(5.cmp(&rank))
                }
                Condition::Compare(_, value) => !matches!(
                    value,
                    bson::Bson::Null
                        | bson::Bson::Array(_)
                        | bson::Bson::MinKey
                        | bson::Bson::MaxKey
                ),
                Condition::In(children) | Condition::And(children) => children.iter().all(exact),
                _ => false,
            }
        }
        fn residual(
            value: &Expression,
            plan: &crate::secondary_bounds::Plan,
        ) -> Result<Expression> {
            Ok(match value {
                Expression::Field(path, condition) if exact(condition) => {
                    let field = plan
                        .components
                        .iter()
                        .find(|field| field.name == path.join_names("."));
                    if let (Some(field), Some(bounds)) =
                        (field, super::bounds::secondary_condition(condition, false)?)
                    {
                        if !field.hashed
                            && !positional_fetch(condition, field.name.as_bytes(), false)
                            && field.logical.intersect(&bounds) == field.logical
                        {
                            Expression::Always(true)
                        } else {
                            value.clone()
                        }
                    } else {
                        value.clone()
                    }
                }
                Expression::And(children) => Expression::And(
                    children
                        .iter()
                        .map(|child| residual(child, plan))
                        .collect::<Result<_>>()?,
                ),
                Expression::Or(children) => Expression::Or(
                    children
                        .iter()
                        .map(|child| residual(child, plan))
                        .collect::<Result<_>>()?,
                ),
                _ => value.clone(),
            })
        }
        Ok(Query {
            root: residual(&self.root, plan)?,
            literal_id: false,
            classic_group: self.classic_group,
        })
    }

    pub(crate) fn secondary_index_bounds(
        &self,
        index: &crate::secondary_scan::Index,
        position: usize,
    ) -> Result<FieldBounds> {
        if let Some(scan) = &index.wildcard {
            if position == scan.position {
                return Ok(FieldBounds {
                    bounds: Some(scan.paths.clone()),
                    scope: None,
                });
            }
            if position == scan.position + 1 && scan.broad {
                return Ok(FieldBounds::default());
            }
        }
        // A wildcard path is a binary field name even if its associated
        // value uses a different collation. Keep the path bound above.
        let same_order = crate::collation::matches_index(&index.spec);
        if !same_order && index.spec.contains_key("partialFilterExpression") {
            return Ok(FieldBounds::default());
        }
        // A hint on a text index visits its members. Its term and score
        // columns have no correspondence to user fields named _fts/_ftsx.
        if crate::text_search::catalog::is_text(&index.spec) {
            return Ok(FieldBounds::default());
        }
        if let Some(kind) = crate::geo::index::Kind::parse(&index.spec)? {
            if let Some((path, near)) = self.near() {
                let (key, direction) = index
                    .spec
                    .get_document("key")
                    .unwrap()
                    .iter()
                    .nth(position)
                    .expect("index position");
                if path.join_names(".") == *key && near.supports(direction) {
                    return Ok(FieldBounds {
                        bounds: Some(near.bounds(kind)?),
                        scope: None,
                    });
                }
                return Ok(FieldBounds::default());
            }
            if let Some((path, predicate)) = self.geographic_predicate() {
                if predicate.bucket && !self.permits_partial_index(&index.spec)? {
                    return Ok(FieldBounds::default());
                }
                if let Some((key, direction)) =
                    index.spec.get_document("key").unwrap().iter().nth(position)
                {
                    if path.join_names(".") == *key && predicate.supports(direction) {
                        return Ok(FieldBounds {
                            bounds: Some(predicate.bounds(kind)?),
                            scope: None,
                        });
                    }
                }
            }
            return Ok(FieldBounds::default());
        }
        if !self.permits_partial_index(&index.spec)? {
            return Ok(FieldBounds::default());
        }
        let context = Context {
            same_order,
            field: index
                .spec
                .get_document("key")
                .expect("normalized index")
                .keys()
                .nth(position)
                .expect("index component"),
            arrays: index.paths.as_ref().map(|paths| &paths[position]),
            sparse: index.spec.get_bool("sparse").unwrap_or(false),
            hashed: index
                .spec
                .get_document("key")
                .expect("normalized index")
                .values()
                .nth(position)
                .is_some_and(|kind| kind.as_str() == Some("hashed")),
        };
        context.expression(&self.root, "", &None, &mut Vec::new())
    }
}

struct Context<'a> {
    same_order: bool,
    field: &'a bson::FieldName,
    arrays: Option<&'a BTreeSet<usize>>,
    sparse: bool,
    hashed: bool,
}

/// A positional key can hold an entire array and omit missing branches
/// encountered by the matcher on sibling documents. Member and null bounds
/// would then skip matches, even on an index with no multikey paths.
pub(super) fn positional_fetch(value: &Condition, path: &[u8], scoped: bool) -> bool {
    fn needs_document(value: &Condition) -> bool {
        match value {
            Condition::And(children) | Condition::In(children) => {
                children.iter().any(needs_document)
            }
            Condition::Compare(_, bson::Bson::Null | bson::Bson::MinKey | bson::Bson::MaxKey)
            | Condition::Internal(_, _)
            | Condition::ElemValue(_)
            | Condition::Not(_) => true,
            _ => false,
        }
    }
    (scoped || needs_document(value)) && positional_path(path)
}

// Scalar comparisons that cannot involve a string have the same ordered
// encoding for every locale. Other clauses remain FETCH predicates.
pub(super) fn independent(value: &Condition) -> bool {
    match value {
        Condition::Compare(_, value) | Condition::Internal(_, value) => {
            !matches!(crate::compare::rank(value), 15 | 20 | 25)
        }
        Condition::In(values) | Condition::And(values) => values.iter().all(independent),
        Condition::Not(child) => independent(child),
        Condition::Exists | Condition::Types(_) | Condition::Modulo(_) | Condition::Never => true,
        _ => false,
    }
}

impl Context<'_> {
    fn expression(
        &self,
        value: &Expression,
        prefix: impl AsRef<[u8]>,
        scope: &Option<Scope>,
        location: &mut Vec<usize>,
    ) -> Result<FieldBounds> {
        let prefix = prefix.as_ref();
        match value {
            Expression::Computed(expr)
                if self.same_order
                    && !self.sparse
                    && !self.hashed
                    && prefix.is_empty()
                    && scope.is_none()
                    && self.arrays.is_some_and(BTreeSet::is_empty) =>
            {
                let Some((path, mut op, bound)) = expr.index_comparison() else {
                    return Ok(FieldBounds::default());
                };
                // Expression paths map over documents and treat numbers as
                // field names. A positional index cannot constrain them.
                if path.join_names(".") != *self.field || positional_path(self.field.as_bytes()) {
                    return Ok(FieldBounds::default());
                }
                // Missing fields share the null index key, but sort below
                // null for $expr. FETCH still evaluates the original match.
                if op == -2 && matches!(bound, bson::Bson::Null) {
                    op = -1;
                }
                Ok(FieldBounds {
                    bounds: Some(super::bounds::computed_comparison(op, &bound)?),
                    scope: None,
                })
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
            Expression::And(children) | Expression::Or(children) => {
                let mut results = Vec::with_capacity(children.len());
                for (i, child) in children.iter().enumerate() {
                    location.push(i);
                    results.push(self.expression(child, prefix, scope, location)?);
                    location.pop();
                }
                Ok(if matches!(value, Expression::And(_)) {
                    self.conjunction(results)
                } else {
                    union(results)
                })
            }
            Expression::Always(false) => Ok(FieldBounds {
                bounds: Some(Bounds::empty()),
                scope: scope.clone(),
            }),
            _ => Ok(FieldBounds::default()),
        }
    }

    fn condition(
        &self,
        value: &Condition,
        path: impl AsRef<[u8]>,
        length: usize,
        scope: &Option<Scope>,
        location: &mut Vec<usize>,
    ) -> Result<FieldBounds> {
        let path = path.as_ref();
        match value {
            Condition::And(children) => {
                let mut results = Vec::with_capacity(children.len());
                for (i, child) in children.iter().enumerate() {
                    location.push(i);
                    results.push(self.condition(child, path, length, scope, location)?);
                    location.pop();
                }
                Ok(self.conjunction(results))
            }
            Condition::ElemObject(child) => {
                let scope = Some(Scope {
                    identity: location.clone(),
                    length,
                });
                location.push(0);
                let result = self.expression(child, path, &scope, location);
                location.pop();
                result
            }
            _ if path != self.field.as_bytes() => Ok(FieldBounds::default()),
            _ if !self.same_order && !independent(value) => Ok(FieldBounds::default()),
            _ if positional_fetch(value, path, scope.is_some()) => Ok(FieldBounds::default()),
            _ if self.hashed => Ok(FieldBounds {
                bounds: hashed_condition(value, self.sparse)?,
                scope: scope.clone(),
            }),
            Condition::ElemValue(child) => Ok(FieldBounds {
                bounds: if self.sparse {
                    super::bounds::secondary_index_condition(value, false, true)?
                } else {
                    super::bounds::secondary_condition(child, false)?
                },
                scope: scope.clone(),
            }),
            _ => {
                let multikey = self.arrays.is_none_or(|paths| {
                    paths
                        .iter()
                        .any(|offset| scope.as_ref().is_none_or(|scope| *offset >= scope.length))
                });
                Ok(FieldBounds {
                    bounds: super::bounds::secondary_index_condition(value, multikey, self.sparse)?,
                    scope: scope.clone(),
                })
            }
        }
    }

    fn conjunction(&self, children: Vec<FieldBounds>) -> FieldBounds {
        let mut result = FieldBounds::default();
        let mut unrestricted: Option<FieldBounds> = None;
        let mut competing = false;
        for child in children {
            let Some(next) = child.bounds else { continue };
            if next == Bounds::all() {
                if let Some(previous) = &mut unrestricted {
                    if previous.scope != child.scope {
                        previous.scope = None;
                    }
                } else {
                    unrestricted = Some(FieldBounds {
                        bounds: Some(next),
                        scope: child.scope,
                    });
                }
                continue;
            }
            if let Some(previous) = &result.bounds {
                let same_element = self.arrays.is_some_and(|paths| {
                    paths.iter().all(|offset| {
                        result.scope.as_ref().is_some_and(|scope| {
                            child.scope.as_ref() == Some(scope) && *offset < scope.length
                        })
                    })
                });
                if previous != &next && !same_element {
                    competing = true;
                }
                result.bounds = Some(previous.intersect(&next));
                if result.scope != child.scope {
                    result.scope = None;
                }
            } else {
                result.bounds = Some(next);
                result.scope = child.scope;
            }
        }
        if result.bounds.is_none() {
            return unrestricted.unwrap_or_default();
        }
        if competing {
            result.bounds = Some(Bounds::all());
            result.scope = None;
        }
        result
    }
}

pub(super) fn hashed_condition(value: &Condition, sparse: bool) -> Result<Option<Bounds>> {
    use bson::Bson;
    let point = |value: &Bson| -> Result<Bounds> {
        let hashed = if crate::collation::simple() {
            crate::expression::hashed_index_key(value)?
        } else {
            crate::expression::hashed_index_key(&crate::collation::comparison_value(value)?)?
        };
        Ok(Bounds::point(crate::ordered_key::encode(&hashed)?))
    };
    Ok(match value {
        Condition::Compare(super::Comparison::Eq, value)
            if !matches!(value, Bson::Array(_)) && !(sparse && matches!(value, Bson::Null)) =>
        {
            Some(point(value)?)
        }
        Condition::In(children) => {
            let mut bounds = Bounds::empty();
            for child in children {
                let Some(next) = hashed_condition(child, sparse)? else {
                    return Ok(None);
                };
                bounds = bounds.union(next);
            }
            Some(bounds)
        }
        Condition::Exists => Some(Bounds::all()),
        Condition::Not(child) if !sparse && matches!(child.as_ref(), Condition::Exists) => {
            Some(point(&Bson::Null)?)
        }
        Condition::Never => Some(Bounds::empty()),
        _ => None,
    })
}

fn union(children: Vec<FieldBounds>) -> FieldBounds {
    let mut result: Option<FieldBounds> = None;
    for child in children {
        let Some(bounds) = child.bounds else {
            return FieldBounds::default();
        };
        if let Some(result) = &mut result {
            result.bounds = Some(result.bounds.take().expect("union bounds").union(bounds));
            if result.scope != child.scope {
                result.scope = None;
            }
        } else {
            result = Some(FieldBounds {
                bounds: Some(bounds),
                scope: child.scope,
            });
        }
    }
    result.unwrap_or(FieldBounds {
        bounds: Some(Bounds::empty()),
        scope: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secondary_bounds::Plan;
    use crate::secondary_scan::{index_order, Index};
    use bson::doc;

    #[test]
    fn positional_bounds_retain_scalar_ranges_and_fetch_member_predicates() {
        let index = Index {
            id: [0; 12],
            spec: doc! {"key":{"a.0":1},"name":"pos"},
            paths: Some(vec![BTreeSet::new()]),
            wildcard: None,
        };
        for filter in [
            doc! {"a.0":{"$elemMatch":{"$eq":5}}},
            doc! {"a.0":{"$elemMatch":{"$in":[5]}}},
            doc! {"a":{"$elemMatch":{"0":5}}},
            doc! {"a.0":null},
            doc! {"a.0":{"$in":[null,5]}},
            doc! {"$expr":{"$eq":["$a.0",5]}},
        ] {
            let query = Query::parse(&filter).unwrap();
            assert!(
                query
                    .secondary_index_bounds(&index, 0)
                    .unwrap()
                    .bounds
                    .is_none(),
                "{filter:?}"
            );
            let plan = Plan::new(&index, &query).unwrap();
            assert_eq!(plan.components[0].logical, Bounds::all(), "{filter:?}");
            assert!(!query.count_secondary_exact(&plan, &index).unwrap());
        }
        let query = Query::parse(&doc! {"a.0":{"$gte":3,"$lt":5}}).unwrap();
        let plan = Plan::new(&index, &query).unwrap();
        assert_ne!(plan.components[0].logical, Bounds::all());
        assert_ne!(plan.components[0].logical, Bounds::empty());
        let sort = crate::sort::Sort::parse(&doc! {"a.0":1}).unwrap().unwrap();
        assert_eq!(index_order(&index, &sort, &plan).unwrap(), None);
        let query = Query::parse(&doc! {"$and":[{"a.0":5},{"a.0":{"$ne":null}}]}).unwrap();
        let plan = Plan::new(&index, &query).unwrap();
        assert!(plan.components[0].logical.is_point());
        assert!(!query.count_secondary_exact(&plan, &index).unwrap());
    }
}
