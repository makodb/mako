//! Candidate index intervals. Residual predicates always validate fetched rows.
use super::{Comparison, Condition, Expression, Query};
use crate::error::Result;
use crate::index_bounds::{Bounds, Endpoint};
use crate::ordered_key::encode;
use bson::Bson;
use std::collections::BTreeSet;

impl Query {
    pub fn identifier_branches(&self) -> Result<Option<Vec<Bounds>>> {
        fn unwrap(value: &Expression) -> &Expression {
            match value {
                Expression::And(children) | Expression::Or(children) if children.len() == 1 => {
                    unwrap(&children[0])
                }
                value => value,
            }
        }
        fn identifier_only(value: &Expression) -> bool {
            match value {
                Expression::Field(path, _) => path.as_ref() == ["_id"],
                Expression::And(children) | Expression::Or(children) => {
                    children.iter().all(identifier_only)
                }
                _ => false,
            }
        }
        let Expression::Or(_) = unwrap(&self.root) else {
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
        flatten(&self.root, &mut children);
        if children.len() < 2
            || !children.iter().all(|child| identifier_only(child))
            || children.iter().all(|child| {
                matches!(unwrap(child), Expression::Field(_, condition)
                if !matches!(single(condition), Condition::And(_)))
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
        let mut branches = Vec::new();
        for child in children {
            let Some(bounds) = expression(child)? else {
                return Ok(None);
            };
            branches.push(bounds);
        }
        Ok(Some(branches))
    }

    pub fn identifier_bounds(&self) -> Result<Option<Bounds>> {
        expression(&self.root)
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
                Expression::Field(_, value) => condition(value),
                Expression::And(children) => children.iter().any(expression),
                Expression::Or(children) => children.iter().all(expression),
                _ => false,
            }
        }
        expression(&self.root)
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
            Expression::Field(_, value) => condition(value, atoms, unknown)?,
            _ => *unknown += 1,
        }
        Ok(())
    }
    let (mut atoms, mut unknown) = (BTreeSet::new(), 0);
    walk(value, &mut atoms, &mut unknown)?;
    Ok((atoms, unknown))
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct Shape(u8, Vec<Shape>);

impl Shape {
    fn group(kind: u8, children: impl IntoIterator<Item = Shape>) -> Self {
        let mut flattened = Vec::new();
        for child in children {
            if child.0 == kind {
                flattened.extend(child.1);
            } else {
                flattened.push(child);
            }
        }
        flattened.sort();
        if flattened.len() == 1 {
            flattened.pop().unwrap()
        } else {
            Self(kind, flattened)
        }
    }
}

fn branch_shape(value: &Expression) -> Shape {
    match value {
        Expression::And(children) => Shape::group(0, children.iter().map(branch_shape)),
        Expression::Or(children) => Shape::group(1, children.iter().map(branch_shape)),
        Expression::Field(_, value) => condition_shape(value),
        _ => unreachable!("only identifier predicates are merged"),
    }
}

fn condition_shape(value: &Condition) -> Shape {
    match value {
        Condition::And(children) => Shape::group(0, children.iter().map(condition_shape)),
        Condition::In(children) if children.len() == 1 => condition_shape(&children[0]),
        Condition::Not(child) => Shape(18, vec![condition_shape(child)]),
        Condition::Never => Shape(24, Vec::new()),
        leaf => Shape(leaf.position_order(), Vec::new()),
    }
}

fn expression(value: &Expression) -> Result<Option<Bounds>> {
    match value {
        Expression::Field(path, predicate) if path.as_ref() == ["_id"] => condition(predicate),
        Expression::And(children) => {
            let mut bounds: Option<Bounds> = None;
            for child in children {
                if let Some(next) = expression(child)? {
                    bounds = Some(bounds.map_or_else(|| next.clone(), |old| old.intersect(&next)));
                }
            }
            Ok(bounds)
        }
        Expression::Or(children) => {
            let mut bounds = Bounds::empty();
            for child in children {
                let Some(next) = expression(child)? else {
                    return Ok(None);
                };
                bounds = bounds.union(next);
            }
            Ok(Some(bounds))
        }
        Expression::Computed(value) => value.identifier_bounds(),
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
            for (code, rank) in [(255, -1), (1, 10), (2, 15), (3, 20), (5, 30),
                (6, 0), (7, 35), (8, 40), (9, 45), (10, 5), (11, 50), (12, 55),
                (13, 60), (14, 15), (15, 65), (16, 10), (17, 47), (18, 10),
                (19, 10), (127, 127)] {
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
