//! Candidate index intervals and placement of branch and outer predicates.
use super::{Comparison, Condition, Expression, Query};
use crate::collation::key as encode;
use crate::error::Result;
use crate::index_bounds::{Bounds, Endpoint};
use bson::Bson;
use bson::FieldPath;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(crate) struct IdentifierBranch {
    pub bounds: Bounds,
    pub filter: Option<Query>,
    pub fetched: bool,
}

#[derive(Clone)]
pub(crate) struct IdentifierBranches {
    pub branches: Vec<IdentifierBranch>,
    pub residual: Query,
}

impl Query {
    pub fn count_identifier_exact(&self) -> bool {
        // Every stored document has an _id. An equality to null cannot
        // include missing fields here, so a count can stay on the index.
        matches!(self.point_id(), Some(Bson::Null))
            || filter_kind(&self.root) == FilterKind::Exact
                && (crate::collation::matches_identifier() || self.collation_independent())
    }

    /// Bounds already enforce exact identifier terms. Keep the predicates
    /// that still need a document when describing the fetch stage.
    pub fn identifier_residual(&self) -> Self {
        // An explicit hint may force a full index scan even though the
        // comparison cannot be expressed in that index's sort order.
        if !self.identifier_order_valid() {
            return self.clone();
        }
        fn residual(value: &Expression) -> Option<Expression> {
            if filter_kind(value) == FilterKind::Exact {
                None
            } else if let Expression::And(children) = value {
                Some(Expression::And(
                    children.iter().filter_map(residual).collect(),
                ))
            } else {
                Some(value.clone())
            }
        }
        Self {
            root: residual(&self.root)
                .unwrap_or(Expression::Always(true))
                .normalize(),
            literal_id: false,
            classic_group: self.classic_group,
        }
    }

    /// Competing access paths for a bounded OR beneath common identifier
    /// predicates. General Boolean factoring and multiple OR choices are
    /// handled separately from this initial enumeration path.
    pub fn identifier_trials(&self) -> Result<Option<[IdentifierBranches; 2]>> {
        self.identifier_trials_with_simple(false)
    }

    pub fn count_identifier_trials(&self) -> Result<Option<[IdentifierBranches; 2]>> {
        self.identifier_trials_with_simple(true)
    }

    fn identifier_trials_with_simple(
        &self,
        split_simple: bool,
    ) -> Result<Option<[IdentifierBranches; 2]>> {
        if !crate::collation::matches_identifier() {
            return Ok(None);
        }
        fn flatten<'a>(node: &'a Expression, parts: &mut Vec<&'a Expression>) {
            if let Expression::And(children) = node {
                for child in children {
                    flatten(child, parts);
                }
            } else {
                parts.push(node);
            }
        }
        let mut parts = Vec::new();
        // Canonical access planning groups same-path equality/regex ORs into
        // membership predicates. Keep the matcher query for output/position
        // handling, and plan against this equivalent normalized tree.
        let root = self.root.clone().normalize_membership()?;
        flatten(&root, &mut parts);
        let mut union = None;
        let mut common = Vec::new();
        let mut residual = Vec::new();
        for part in parts {
            if matches!(part, Expression::Or(_)) {
                if union.replace(part).is_some() {
                    return Ok(None);
                }
            } else if expression(part)?.is_some() {
                common.push(part.clone());
            } else {
                residual.push(part.clone());
            }
        }
        let Some(union) = union.filter(|_| !common.is_empty()) else {
            return Ok(None);
        };
        let common = Query {
            root: Expression::And(common),
            literal_id: false,
            classic_group: self.classic_group,
        };
        let bounds = common
            .identifier_bounds()?
            .expect("indexed common predicates");
        let (atoms, _) = comparison_terms(&common.root)?;
        let query = Query {
            root: remove_common(union, &atoms)?,
            literal_id: false,
            classic_group: self.classic_group,
        };
        let Some(mut branches) = query.identifier_branches_inner(split_simple)? else {
            return Ok(None);
        };
        for branch in &mut branches.branches {
            branch.bounds = branch.bounds.intersect(&bounds);
        }
        branches
            .branches
            .retain(|branch| !branch.bounds.intervals.is_empty());
        // Exact common conditions are already enforced by every branch's
        // bounds. Inexact common predicates still need an outer check.
        if filter_kind(&common.root) != FilterKind::Exact {
            residual.push(common.root.clone());
        }
        branches.residual = Query {
            root: Expression::And(residual),
            literal_id: false,
            classic_group: self.classic_group,
        };
        let scan = IdentifierBranches {
            branches: vec![IdentifierBranch {
                bounds,
                filter: None,
                fetched: false,
            }],
            residual: self.clone(),
        };
        Ok(Some([branches, scan]))
    }

    pub fn identifier_branches(&self) -> Result<Option<IdentifierBranches>> {
        self.identifier_branches_inner(false)
    }

    fn identifier_branches_inner(&self, split_simple: bool) -> Result<Option<IdentifierBranches>> {
        if !crate::collation::matches_identifier() {
            return Ok(None);
        }
        fn unwrap(value: &Expression) -> &Expression {
            match value {
                Expression::And(children) | Expression::Or(children) if children.len() == 1 => {
                    unwrap(&children[0])
                }
                value => value,
            }
        }
        // An outer predicate with no identifier bounds stays above the OR.
        // Common indexed predicates can introduce candidate-plan trials and
        // require a separate planning path.
        let mut root = unwrap(&self.root);
        let mut residuals = Vec::new();
        if let Expression::And(parts) = root {
            let mut candidate = None;
            for part in parts {
                if matches!(unwrap(part), Expression::Or(_)) {
                    if candidate.replace(unwrap(part)).is_some() {
                        return Ok(None);
                    }
                } else if expression(part)?.is_some() {
                    return Ok(None);
                } else {
                    residuals.push(part.clone());
                }
            }
            let Some(candidate) = candidate else {
                return Ok(None);
            };
            root = candidate;
        }
        let Expression::Or(_) = root else {
            return Ok(None);
        };
        fn flatten<'a>(value: &'a Expression, children: &mut Vec<&'a Expression>) {
            match unwrap(value) {
                Expression::Or(nested) => {
                    // Normalization keeps direct children first, then appends
                    // the recursively flattened children of absorbed ORs.
                    for child in nested {
                        if !matches!(unwrap(child), Expression::Or(_)) {
                            children.push(unwrap(child));
                        }
                    }
                    for child in nested {
                        if matches!(unwrap(child), Expression::Or(_)) {
                            flatten(child, children);
                        }
                    }
                }
                value => children.push(value),
            }
        }
        let mut children = Vec::new();
        flatten(root, &mut children);
        if children.len() < 2
            || !split_simple
                && children.iter().all(|child| {
                    matches!(unwrap(child), Expression::Field(path, condition)
                if path.as_ref() == ["_id"] && !matches!(single(condition), Condition::And(_)))
                })
        {
            return Ok(None);
        }
        simplify_branches(&mut children)?;
        if children.len() < 2 {
            return Ok(None);
        }
        // Branches are normalized by operator shape before their first heads
        // are prefetched. Values do not break ties: equal shapes keep input
        // order, including when their intervals overlap.
        children.sort_by_cached_key(|child| branch_shape(child));
        let mut plans: Vec<(Bounds, Vec<&Expression>, FilterKind)> = Vec::new();
        for child in children {
            let Some(bounds) = expression(child)? else {
                return Ok(None);
            };
            let kind = filter_kind(child);
            // Equal scans with no key filter share one FETCH/OR filter. Key
            // filters must remain distinct even when their intervals agree.
            if !has_key_filter(child) {
                if let Some((_, grouped, old_kind)) = plans.iter_mut().find(|(old, group, _)| {
                    *old == bounds && group.iter().all(|node| !has_key_filter(node))
                }) {
                    grouped.push(child);
                    *old_kind = (*old_kind).max(kind);
                    continue;
                }
            }
            plans.push((bounds, vec![child], kind));
        }
        if plans.len() < 2 {
            return Ok(None);
        }
        Ok(Some(IdentifierBranches {
            branches: plans
                .into_iter()
                .map(|(bounds, group, kind)| {
                    let filter = (kind != FilterKind::Exact).then(|| Query {
                        root: if group.len() == 1 {
                            group[0].clone()
                        } else {
                            Expression::Or(group.into_iter().cloned().collect())
                        },
                        literal_id: false,
                        classic_group: self.classic_group,
                    });
                    IdentifierBranch {
                        bounds,
                        filter,
                        fetched: kind == FilterKind::Fetch,
                    }
                })
                .collect(),
            residual: Query {
                root: Expression::And(residuals),
                literal_id: false,
                classic_group: self.classic_group,
            },
        }))
    }

    fn identifier_order_valid(&self) -> bool {
        // Numeric predicates still have valid intervals on the physical
        // index when a different collation applies to the query.
        fn independent(expr: &Expression) -> bool {
            match expr {
                Expression::And(children) | Expression::Or(children) => {
                    children.iter().all(independent)
                }
                Expression::Field(path, condition) => {
                    path.as_ref() != ["_id"] || super::secondary::independent(condition)
                }
                Expression::Computed(_) => false,
                _ => true,
            }
        }
        if crate::collation::matches_identifier() {
            crate::collation::simple() || !self.standalone_regex()
        } else {
            independent(&self.root)
        }
    }

    pub fn identifier_bounds(&self) -> Result<Option<Bounds>> {
        if self.identifier_order_valid() {
            expression(&self.root)
        } else {
            Ok(None)
        }
    }

    pub fn trivially_false(&self) -> bool {
        fn condition(value: &Condition) -> bool {
            match value {
                Condition::Never => true,
                Condition::In(children) => children.is_empty(),
                Condition::And(children) => children.iter().any(condition),
                _ => false,
            }
        }
        fn expression(value: &Expression) -> bool {
            match value {
                Expression::Always(false) => true,
                Expression::Field(_, value) => condition(value),
                Expression::And(children) => children.iter().any(expression),
                Expression::Or(children) => children.iter().all(expression),
                _ => false,
            }
        }
        expression(&self.root)
    }
}

fn secondary_conjunction(
    children: impl IntoIterator<Item = Result<Option<Bounds>>>,
    multikey: bool,
) -> Result<Option<Bounds>> {
    let mut bounds: Option<Bounds> = None;
    let mut competing = false;
    for child in children {
        if let Some(next) = child? {
            // Unbounded predicates do not create an alternative index scan.
            if next == Bounds::all() {
                continue;
            }
            if let Some(previous) = &bounds {
                if multikey && previous != &next {
                    competing = true;
                }
                bounds = Some(previous.intersect(&next));
            } else {
                bounds = Some(next);
            }
        }
    }
    Ok(if competing {
        Some(Bounds::all())
    } else {
        bounds
    })
}

pub(super) fn secondary_condition(value: &Condition, multikey: bool) -> Result<Option<Bounds>> {
    secondary_condition_inner(value, multikey)?
        .map(crate::secondary_type_bounds::normalize)
        .transpose()
}

/// A sparse index omits absent paths. Predicates admitting missing values stay
/// on FETCH; other conjuncts can still supply its bounds. Value elemMatch
/// compares actual array elements, so its null equalities remain indexable.
pub(super) fn secondary_index_condition(
    value: &Condition,
    multikey: bool,
    sparse: bool,
) -> Result<Option<Bounds>> {
    if !sparse {
        return secondary_condition(value, multikey);
    }
    fn null_equality(value: &Condition) -> bool {
        match single(value) {
            Condition::Compare(Comparison::Eq, Bson::Null) => true,
            Condition::In(children) => {
                !children.is_empty()
                    && children.iter().all(|child| {
                        matches!(
                            single(child),
                            Condition::Compare(Comparison::Eq, Bson::Null)
                        )
                    })
            }
            _ => false,
        }
    }
    fn sparse_bounds(value: &Condition, multikey: bool, element: bool) -> Result<Option<Bounds>> {
        match single(value) {
            Condition::And(children) => secondary_conjunction(
                children
                    .iter()
                    .map(|child| sparse_bounds(child, multikey, element)),
                multikey,
            ),
            Condition::ElemValue(child) => {
                if value_indexable(child)? {
                    sparse_bounds(child, false, true)
                } else {
                    Ok(None)
                }
            }
            Condition::Compare(Comparison::Eq | Comparison::Gte | Comparison::Lte, Bson::Null)
                if !element =>
            {
                Ok(None)
            }
            Condition::In(children)
                if !element
                    && children.iter().any(|child| {
                        matches!(
                            single(child),
                            Condition::Compare(Comparison::Eq, Bson::Null)
                        )
                    }) =>
            {
                Ok(None)
            }
            Condition::Not(child) if !null_equality(child) => Ok(None),
            Condition::Internal(op, operand)
                if op.accepts(0.cmp(&crate::compare::rank(operand))) =>
            {
                Ok(None)
            }
            value => secondary_condition_inner(value, multikey),
        }
    }
    sparse_bounds(value, multikey, false)?
        .map(crate::secondary_type_bounds::normalize)
        .transpose()
}

pub(super) const TYPE_RANKS: &[(u8, i32)] = &[
    (255, -1),
    (1, 10),
    (2, 15),
    (3, 20),
    (5, 30),
    (6, 0),
    (7, 35),
    (8, 40),
    (9, 45),
    (10, 5),
    (11, 50),
    (12, 55),
    (13, 60),
    (14, 15),
    (15, 65),
    (16, 10),
    (17, 47),
    (18, 10),
    (19, 10),
    (127, 127),
];

fn secondary_condition_inner(value: &Condition, multikey: bool) -> Result<Option<Bounds>> {
    match single(value) {
        // A bucket comparison uses BSON order across types. Keep the
        // residual for paths that encounter arrays or missing values.
        Condition::Internal(op, operand) if !multikey => {
            let mut range = ordered_comparison(*op, encode(operand)?);
            let rank = crate::compare::rank(operand);
            if op.accepts(0.cmp(&rank)) && !op.accepts(5.cmp(&rank)) {
                range = range.union(Bounds::point(encode(&Bson::Null)?));
            }
            Ok(Some(range))
        }
        Condition::Types(types) if !types.matches_code(4) => {
            let mut bounds = Bounds::empty();
            for &(code, rank) in TYPE_RANKS {
                if types.matches_code(code) {
                    let next = match code {
                        255 => Bounds::point(encode(&Bson::MinKey)?),
                        127 => Bounds::point(encode(&Bson::MaxKey)?),
                        6 => Bounds::point(encode(&Bson::Undefined)?),
                        10 => Bounds::point(encode(&Bson::Null)?),
                        _ => type_bounds(rank),
                    };
                    bounds = bounds.union(next);
                }
            }
            Ok(Some(bounds))
        }
        Condition::And(children) => secondary_conjunction(
            children
                .iter()
                .map(|child| secondary_condition(child, multikey)),
            multikey,
        ),
        // Every inner predicate tests the same array element.
        Condition::ElemValue(child) => {
            if value_indexable(child)? {
                secondary_condition(child, false)
            } else {
                Ok(None)
            }
        }
        Condition::Compare(Comparison::Lte | Comparison::Gte, Bson::Null) => {
            Ok(Some(Bounds::point(encode(&Bson::Null)?)))
        }
        Condition::Compare(Comparison::Lt, Bson::MaxKey)
        | Condition::Compare(Comparison::Gt, Bson::MinKey)
            if multikey =>
        {
            Ok(Some(Bounds::all()))
        }
        // A multikey null exclusion cannot generally be answered by excluding
        // null index keys. MongoDB keeps this as a fetch predicate.
        Condition::Not(child)
            if multikey
                && matches!(
                    single(child),
                    Condition::Compare(Comparison::Eq, Bson::Null)
                ) =>
        {
            Ok(None)
        }
        Condition::Not(child) if multikey => {
            if let Condition::In(children) = single(child) {
                let has_null = children.iter().any(|child| {
                    matches!(
                        single(child),
                        Condition::Compare(Comparison::Eq, Bson::Null)
                    )
                });
                let null_and_empty = children.len() == 2 && children.iter().any(|child| {
                    matches!(single(child), Condition::Compare(Comparison::Eq, Bson::Array(values)) if values.is_empty())
                });
                if has_null && !null_and_empty {
                    return Ok(None);
                }
            }
            condition(value)
        }
        value => condition(value),
    }
}

fn value_indexable(value: &Condition) -> Result<bool> {
    match single(value) {
        Condition::And(children) => {
            for child in children {
                if !value_indexable(child)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Condition::Compare(_, _)
        | Condition::In(_)
        | Condition::Exists
        | Condition::Regex(_)
        | Condition::Modulo(_)
        | Condition::Types(_) => Ok(condition(value)?.is_some()),
        Condition::Not(child)
            if matches!(
                single(child),
                Condition::Compare(_, _) | Condition::In(_) | Condition::Exists
            ) =>
        {
            Ok(condition(value)?.is_some())
        }
        // A value elemMatch is indexed as one predicate only when every child
        // is indexable. A useful sibling cannot rescue bits, size or a negated
        // regex/modulo/type predicate inside the same element match.
        _ => Ok(false),
    }
}

/// Common atoms are enforced above the OR or by every candidate's bounds.
/// Removing their repeated occurrences before index tagging matters to branch
/// order: a remaining comparison has a different shape from a conjunction.
fn remove_common(value: &Expression, common: &BTreeSet<Vec<u8>>) -> Result<Expression> {
    match value {
        Expression::And(children) | Expression::Or(children) => {
            let children = children
                .iter()
                .map(|child| remove_common(child, common))
                .collect::<Result<Vec<_>>>()?;
            if matches!(value, Expression::Or(_)) {
                Ok(Expression::Or(children))
            } else {
                Ok(Expression::And(
                    children
                        .into_iter()
                        .filter(|child| !matches!(child, Expression::Always(true)))
                        .collect(),
                ))
            }
        }
        Expression::Field(path, Condition::And(children)) => {
            let children = children
                .iter()
                .map(|condition| {
                    remove_common(&Expression::Field(path.clone(), condition.clone()), common)
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Expression::And(
                children
                    .into_iter()
                    .filter(|child| !matches!(child, Expression::Always(true)))
                    .collect(),
            ))
        }
        value => {
            let (atoms, unknown) = comparison_terms(value)?;
            Ok(
                if unknown == 0 && !atoms.is_empty() && atoms.is_subset(common) {
                    Expression::Always(true)
                } else {
                    value.clone()
                },
            )
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FilterKind {
    Exact,
    Key,
    Fetch,
}

pub(super) fn count_condition_exact(value: &Condition) -> bool {
    condition_filter(value) == FilterKind::Exact
}

impl Query {
    /// An ordered scan can check a single inexact scalar predicate on its
    /// key. An empty check denotes tight regex bounds, including on arrays.
    /// Other multikey predicates need a FETCH to recheck the whole record.
    pub(crate) fn secondary_key_check(
        &self,
        plan: &crate::secondary_bounds::Plan,
        index: &crate::secondary_scan::Index,
    ) -> Result<Option<bson::Document>> {
        if index.wildcard.is_some()
            || index.spec.contains_key("collation")
            || !crate::collation::matches_index(&index.spec)
        {
            return Ok(None);
        }
        let mut node = &self.root;
        while let Expression::And(children) = node {
            let [only] = children.as_slice() else {
                return Ok(None);
            };
            node = only;
        }
        let Expression::Field(path, condition) = node else {
            return Ok(None);
        };
        let condition = single(condition);
        if condition_filter(condition) != FilterKind::Key {
            return Ok(None);
        }
        let name = path.join_names(".");
        let Some(field) = plan.components.iter().find(|c| !c.hashed && c.name == name) else {
            return Ok(None);
        };
        let Some(bounds) = secondary_condition(condition, index.dedup())? else {
            return Ok(None);
        };
        if bounds.intersect(&field.logical) != field.logical {
            return Ok(None);
        }
        if matches!(condition, Condition::Regex(regex) if regex.exact_prefix()) {
            return Ok(Some(bson::Document::new()));
        }
        if index.dedup() {
            return Ok(None);
        }
        self.explain_filter().map(Some)
    }
}

fn condition_filter(value: &Condition) -> FilterKind {
    match single(value) {
        Condition::And(children) | Condition::In(children) => children
            .iter()
            .map(condition_filter)
            .max()
            .unwrap_or(FilterKind::Exact),
        Condition::Compare(_, Bson::Array(_) | Bson::Null) => FilterKind::Fetch,
        Condition::Compare(_, _) | Condition::Never => FilterKind::Exact,
        Condition::Regex(_) | Condition::Modulo(_) => FilterKind::Key,
        Condition::Types(types) => {
            if [4, 6, 10].into_iter().any(|code| types.matches_code(code)) {
                FilterKind::Fetch
            } else {
                let numbers = [1, 16, 18, 19]
                    .into_iter()
                    .filter(|code| types.matches_code(*code))
                    .count();
                if (1..4).contains(&numbers) || types.matches_code(2) != types.matches_code(14) {
                    FilterKind::Key
                } else {
                    FilterKind::Exact
                }
            }
        }
        Condition::Not(child) => match single(child) {
            Condition::Compare(_, value) if !matches!(value, Bson::Array(_)) => FilterKind::Exact,
            Condition::In(children)
                if children.iter().all(|child| {
                    matches!(single(child),
        Condition::Compare(_, value) if !matches!(value, Bson::Array(_)))
                }) =>
            {
                FilterKind::Exact
            }
            _ => FilterKind::Fetch,
        },
        _ => FilterKind::Fetch,
    }
}

fn filter_kind(value: &Expression) -> FilterKind {
    match value {
        Expression::And(children) | Expression::Or(children) => children
            .iter()
            .map(filter_kind)
            .max()
            .unwrap_or(FilterKind::Exact),
        Expression::Field(path, condition) if path.as_ref() == ["_id"] => {
            condition_filter(condition)
        }
        Expression::Always(_) => FilterKind::Exact,
        _ => FilterKind::Fetch,
    }
}

fn has_key_filter(value: &Expression) -> bool {
    fn condition(value: &Condition) -> bool {
        match value {
            Condition::And(children) | Condition::In(children) => children.iter().any(condition),
            value => condition_filter(value) == FilterKind::Key,
        }
    }
    match value {
        Expression::And(children) | Expression::Or(children) => children.iter().any(has_key_filter),
        Expression::Field(path, value) if path.as_ref() == ["_id"] => condition(value),
        _ => false,
    }
}

/// Absorb repeated conjunctions before constructing live branch cursors.
/// Equal bounds alone are insufficient: distinct residual predicates can have
/// the same intervals but different branch lifetimes.
fn simplify_branches(children: &mut Vec<&Expression>) -> Result<()> {
    // The reference bounds its Boolean simplifier by unique predicates and
    // minterms. General Boolean rewrites remain separate from this conjunction
    // absorption pass.
    if children.len() > 1000 {
        return Ok(());
    }
    let terms = children
        .iter()
        .map(|child| comparison_terms(child))
        .collect::<Result<Vec<_>>>()?;
    let mut unique = BTreeSet::new();
    let mut unknown = 0;
    for (atoms, extra) in &terms {
        unique.extend(atoms.iter());
        unknown += *extra;
    }
    if unique.len() + unknown > 64 {
        return Ok(());
    }
    let keep = terms
        .iter()
        .enumerate()
        .map(|(i, (atoms, _))| {
            !terms.iter().enumerate().any(|(j, (other, extra))| {
                i != j
                    && *extra == 0
                    && other.is_subset(atoms)
                    && (other.len() < atoms.len() || j < i || terms[i].1 != 0)
            })
        })
        .collect::<Vec<_>>();
    let mut index = 0;
    children.retain(|_| {
        let keep = keep[index];
        index += 1;
        keep
    });
    Ok(())
}

fn comparison_terms(value: &Expression) -> Result<(BTreeSet<Vec<u8>>, usize)> {
    fn atom(value: &Condition) -> Result<Option<Vec<u8>>> {
        Ok(match single(value) {
            Condition::Compare(_, operand) => {
                let mut key = vec![single(value).position_order()];
                key.extend(encode(operand)?);
                Some(key)
            }
            Condition::Exists => Some(vec![12]),
            Condition::Not(child) => atom(child)?.map(|mut key| {
                key.insert(0, 18);
                key
            }),
            Condition::Types(types) => {
                let mut key = vec![20];
                key.extend(
                    (1..=19)
                        .chain([127, 255])
                        .filter(|code| types.matches_code(*code)),
                );
                Some(key)
            }
            _ => None,
        })
    }
    fn condition(
        value: &Condition,
        atoms: &mut BTreeSet<Vec<u8>>,
        unknown: &mut usize,
    ) -> Result<()> {
        if let Condition::And(children) = value {
            for child in children {
                condition(child, atoms, unknown)?;
            }
        } else if let Some(key) = atom(value)? {
            atoms.insert(key);
        } else {
            *unknown += 1;
        }
        Ok(())
    }
    fn walk(value: &Expression, atoms: &mut BTreeSet<Vec<u8>>, unknown: &mut usize) -> Result<()> {
        match value {
            Expression::And(children) => {
                for child in children {
                    walk(child, atoms, unknown)?;
                }
            }
            Expression::Field(path, value) => {
                let mut local = BTreeSet::new();
                condition(value, &mut local, unknown)?;
                let path = path.join_names(".");
                for atom in local {
                    let mut key = (path.len() as u32).to_le_bytes().to_vec();
                    key.extend(path.as_bytes());
                    key.extend(atom);
                    atoms.insert(key);
                }
            }
            _ => *unknown += 1,
        }
        Ok(())
    }
    let (mut atoms, mut unknown) = (BTreeSet::new(), 0);
    walk(value, &mut atoms, &mut unknown)?;
    Ok((atoms, unknown))
}

// Access planning sorts tagged predicates before unindexed residuals, then
// by path, operator and children. The only index currently available is _id_.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct Shape(bool, bson::FieldName, u8, Vec<Shape>);

impl Shape {
    fn group(kind: u8, children: impl IntoIterator<Item = Shape>) -> Self {
        let mut flattened = Vec::new();
        for child in children {
            if child.2 == kind && child.1.is_empty() {
                flattened.extend(child.3);
            } else {
                flattened.push(child);
            }
        }
        flattened.sort();
        if flattened.len() == 1 {
            flattened.pop().unwrap()
        } else {
            Self(
                flattened.iter().all(|child| child.0),
                bson::FieldName::default(),
                kind,
                flattened,
            )
        }
    }

    fn untag(mut self) -> Self {
        self.0 = true;
        self.3 = self.3.into_iter().map(Self::untag).collect();
        self.3.sort();
        self
    }
}

fn branch_shape(value: &Expression) -> Shape {
    match value {
        Expression::And(children) => Shape::group(0, children.iter().map(branch_shape)),
        Expression::Or(children) => Shape::group(1, children.iter().map(branch_shape)),
        Expression::Nor(children) => {
            let mut children = children
                .iter()
                .map(|child| branch_shape(child).untag())
                .collect::<Vec<_>>();
            children.sort();
            Shape(true, bson::FieldName::default(), 19, children)
        }
        Expression::Field(path, value) => condition_shape(value, path.join_names(".")),
        Expression::Computed(_) => Shape(true, bson::FieldName::default(), 23, Vec::new()),
        Expression::Schema(_) => Shape(true, bson::FieldName::default(), 44, Vec::new()),
        Expression::Text(_) => Shape(true, bson::FieldName::default(), 25, Vec::new()),
        Expression::Where(_) => Shape(true, bson::FieldName::default(), 26, Vec::new()),
        Expression::Always(value) => Shape(
            true,
            bson::FieldName::default(),
            if *value { 25 } else { 24 },
            Vec::new(),
        ),
    }
}

fn condition_shape(value: &Condition, path: impl AsRef<[u8]>) -> Shape {
    let path = path.as_ref();
    let unindexed = path != b"_id" || !condition(value).is_ok_and(|bounds| bounds.is_some());
    match value {
        Condition::And(children) => {
            Shape::group(0, children.iter().map(|child| condition_shape(child, path)))
        }
        Condition::In(children) if children.len() == 1 => condition_shape(&children[0], path),
        Condition::Not(child) => Shape(
            unindexed,
            bson::FieldName::default(),
            18,
            vec![condition_shape(child, path)],
        ),
        Condition::ElemObject(child) => Shape(
            true,
            bson::FieldName::from(path),
            2,
            vec![branch_shape(child).untag()],
        ),
        Condition::ElemValue(child) => {
            let mut children = match child.as_ref() {
                Condition::And(children) => children
                    .iter()
                    .map(|child| condition_shape(child, ""))
                    .collect(),
                child => vec![condition_shape(child, "")],
            };
            children.sort();
            Shape(true, bson::FieldName::from(path), 3, children)
        }
        Condition::Never => Shape(true, bson::FieldName::default(), 24, Vec::new()),
        leaf => Shape(
            unindexed,
            bson::FieldName::from(path),
            leaf.position_order(),
            Vec::new(),
        ),
    }
}

fn expression(value: &Expression) -> Result<Option<Bounds>> {
    field_expression(value, "_id")
}

fn field_expression(value: &Expression, field: &str) -> Result<Option<Bounds>> {
    match value {
        Expression::Field(path, predicate) if path.join_names(".") == field => condition(predicate),
        Expression::And(children) => {
            let mut bounds: Option<Bounds> = None;
            for child in children {
                if let Some(next) = field_expression(child, field)? {
                    bounds = Some(bounds.map_or_else(|| next.clone(), |old| old.intersect(&next)));
                }
            }
            Ok(bounds)
        }
        Expression::Or(children) => {
            let mut bounds = Bounds::empty();
            for child in children {
                let Some(next) = field_expression(child, field)? else {
                    return Ok(None);
                };
                bounds = bounds.union(next);
            }
            Ok(Some(bounds))
        }
        Expression::Computed(value) if field == "_id" => value.identifier_bounds(),
        Expression::Always(false) => Ok(Some(Bounds::empty())),
        _ => Ok(None),
    }
}

fn single(value: &Condition) -> &Condition {
    match value {
        Condition::And(children) if children.len() == 1 => single(&children[0]),
        _ => value,
    }
}

fn condition(value: &Condition) -> Result<Option<Bounds>> {
    Ok(Some(match single(value) {
        Condition::Compare(operator, value) => comparison(*operator, value)?,
        Condition::And(children) => {
            let mut bounds: Option<Bounds> = None;
            for child in children {
                if let Some(next) = condition(child)? {
                    bounds = Some(bounds.map_or_else(|| next.clone(), |old| old.intersect(&next)));
                }
            }
            return Ok(bounds);
        }
        Condition::In(children) => {
            let mut bounds = Bounds::empty();
            for child in children {
                let Some(next) = condition(child)? else { return Ok(None); };
                bounds = bounds.union(next);
            }
            bounds
        }
        Condition::Not(child) => match single(child) {
            Condition::Exists => Bounds::point(encode(&Bson::Null)?),
            Condition::Compare(_, value) if !matches!(value, Bson::Array(_)) => {
                condition(child)?.expect("scalar comparison bounds").complement()
            }
            Condition::In(children) if !children.is_empty() && children.iter().all(|child| {
                matches!(single(child), Condition::Compare(Comparison::Eq, value) if !matches!(value, Bson::Array(_)))
            }) => condition(child)?.expect("scalar membership bounds").complement(),
            // The null/empty-array exclusion has its own exact index rewrite.
            Condition::In(children) if children.len() == 2 && children.iter().any(|child| {
                matches!(single(child), Condition::Compare(Comparison::Eq, Bson::Null))
            }) && children.iter().any(|child| {
                matches!(single(child), Condition::Compare(Comparison::Eq, Bson::Array(values)) if values.is_empty())
            }) => Bounds::point(encode(&Bson::Null)?)
                .union(Bounds::point(encode(&Bson::Array(Vec::new()))?)).complement(),
            _ => return Ok(None),
        },
        Condition::Exists => Bounds::all(),
        Condition::Types(types) => {
            if types.matches_code(4) { return Ok(Some(Bounds::all())); }
            let mut bounds = Bounds::empty();
            for &(code, rank) in TYPE_RANKS {
                if types.matches_code(code) { bounds = bounds.union(type_bounds(rank)); }
            }
            bounds
        }
        Condition::Modulo(_) => type_bounds(10),
        Condition::Regex(regex) => regex.identifier_bounds()?,
        Condition::Never => Bounds::empty(),
        _ => return Ok(None),
    }))
}

pub(crate) fn type_bounds(rank: i32) -> Bounds {
    Bounds::range(
        Endpoint::new(vec![(rank + 2) as u8], true),
        Endpoint::new(vec![(rank + 3) as u8], false),
    )
}

fn comparison(operator: Comparison, value: &Bson) -> Result<Bounds> {
    let key = encode(value)?;
    if let Bson::Array(values) = value {
        let first = values.first().unwrap_or(&Bson::Undefined);
        let first_key = encode(first)?;
        return Ok(match operator {
            Comparison::Eq => Bounds::point(key).union(Bounds::point(first_key)),
            Comparison::Lt | Comparison::Lte => Bounds::range(
                Endpoint::new(vec![1], true),
                Endpoint::new(key.max(first_key), true),
            ),
            Comparison::Gt | Comparison::Gte => Bounds::range(
                Endpoint::new(
                    if values.is_empty() {
                        vec![1]
                    } else {
                        key.min(first_key)
                    },
                    true,
                ),
                Endpoint::new(vec![129], true),
            ),
        });
    }
    if matches!(operator, Comparison::Eq) {
        return Ok(Bounds::point(key));
    }
    if crate::compare::is_nan(value) {
        return Ok(if matches!(operator, Comparison::Lte | Comparison::Gte) {
            Bounds::point(key)
        } else {
            Bounds::empty()
        });
    }
    let bracket = if matches!(value, Bson::MinKey | Bson::MaxKey) {
        Bounds::all()
    } else if crate::compare::rank(value) == 10 {
        Bounds::range(
            Endpoint::new(encode(&Bson::Double(f64::NEG_INFINITY))?, true),
            Endpoint::new(encode(&Bson::Double(f64::INFINITY))?, true),
        )
    } else if crate::compare::rank(value) == 15 {
        // A type prefix is below the smallest string. Use the real
        // lower edge so $lt on the empty comparison key yields no range.
        Bounds::range(
            Endpoint::new(
                crate::ordered_key::encode(&Bson::String(String::new()))?,
                true,
            ),
            Endpoint::new(vec![18], false),
        )
    } else {
        type_bounds(crate::compare::rank(value))
    };
    Ok(bracket.intersect(&ordered_comparison(operator, key)))
}

fn ordered_comparison(operator: Comparison, key: Vec<u8>) -> Bounds {
    match operator {
        Comparison::Eq => Bounds::point(key),
        Comparison::Lt | Comparison::Lte => Bounds::range(
            Endpoint::new(vec![1], true),
            Endpoint::new(key, matches!(operator, Comparison::Lte)),
        ),
        Comparison::Gt | Comparison::Gte => Bounds::range(
            Endpoint::new(key, matches!(operator, Comparison::Gte)),
            Endpoint::new(vec![129], true),
        ),
    }
}

pub(crate) fn computed_comparison(operator: i8, value: &Bson) -> Result<Bounds> {
    let operator = match operator {
        -2 => Comparison::Lt,
        -1 => Comparison::Lte,
        0 => Comparison::Eq,
        1 => Comparison::Gte,
        2 => Comparison::Gt,
        _ => unreachable!("ordered comparison operator"),
    };
    Ok(ordered_comparison(operator, encode(value)?))
}
