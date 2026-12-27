use super::{Condition, Expression, Query};
use crate::error::{Error, Result};
use crate::geo::near::Near;
use bson::FieldName;
use std::sync::Arc;

type Location<'a> = (&'a [FieldName], &'a Arc<Near>);

impl Query {
    pub(crate) fn near(&self) -> Option<Location<'_>> {
        fn find(expr: &Expression) -> Option<Location<'_>> {
            match expr {
                Expression::And(children) | Expression::Or(children) => {
                    children.iter().find_map(find)
                }
                Expression::Field(path, Condition::Near(near)) => Some((path, near)),
                _ => None,
            }
        }
        find(&self.root)
    }

    pub(crate) fn without_near(&self) -> Self {
        fn strip(expr: &mut Expression) {
            match expr {
                Expression::And(children) | Expression::Or(children) => {
                    children.iter_mut().for_each(strip)
                }
                Expression::Field(_, Condition::Near(_)) => *expr = Expression::Always(true),
                _ => (),
            }
        }
        let mut query = self.clone();
        strip(&mut query.root);
        query
    }

    /// Split exact scalar conjuncts on companion keys from residual
    /// predicates. Compounding unrelated array elements is unsafe, so
    /// keep those predicates on the document.
    pub(crate) fn proximity_constraints(
        &self,
        index: &crate::secondary_scan::Index,
    ) -> Result<(Vec<crate::index_bounds::Bounds>, Query, Query)> {
        use crate::index_bounds::Bounds;
        use bson::{Bson, FieldPath};
        fn simple(c: &Condition) -> bool {
            match c {
                Condition::Compare(_, v) => !matches!(
                    v,
                    Bson::Array(_) | Bson::Document(_) | Bson::Null | Bson::MinKey | Bson::MaxKey
                ),
                Condition::In(children) | Condition::And(children) => {
                    !children.is_empty() && children.iter().all(simple)
                }
                _ => false,
            }
        }
        let pattern = index.spec.get_document("key").unwrap();
        let mut fields = vec![Bounds::all(); pattern.len()];
        let mut residual = self
            .without_near()
            .without_partial_guarantees(&index.spec)?;
        residual.simplify_explain_residual();
        let predicates = match residual.root {
            Expression::And(children) => children,
            expression => vec![expression],
        };
        let mut covered = Vec::new();
        let mut other = Vec::new();
        let same = crate::collation::matches_index(&index.spec);
        for expression in predicates {
            if let Expression::Field(path, c) = &expression {
                let name = path.join_names(".");
                let pos = pattern.iter().position(|(field, direction)| {
                    *field == name
                        && matches!(direction, Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_))
                });
                if let Some(pos) = pos {
                    let scalar = index
                        .paths
                        .as_ref()
                        .is_some_and(|paths| paths[pos].is_empty());
                    if scalar && simple(c) && (same || super::secondary::independent(c)) {
                        if let Some(bounds) = super::bounds::secondary_condition(c, false)? {
                            fields[pos] = fields[pos].intersect(&bounds);
                            covered.push(expression);
                            continue;
                        }
                    }
                }
            }
            other.push(expression);
        }
        let build = |predicates| {
            let mut query = Query {
                root: Expression::And(predicates),
                literal_id: false,
                classic_group: self.classic_group,
            };
            query.simplify_explain_residual();
            query
        };
        Ok((fields, build(covered), build(other)))
    }

    /// Revalidate the membership of a record previously selected through
    /// an index. A concurrent update can change its nearest location.
    pub(crate) fn recheck_selected(&self, document: &bson::Document) -> Result<bool> {
        if let Some((path, near)) = self.near() {
            return Ok(
                near.closest(document, path)?.is_some() && self.without_near().matches(document)?
            );
        }
        self.matches(document)
    }
}

// A proximity predicate sorts the whole result. Only a conjunct can do
// that unambiguously. A single-child OR is eliminated by normalization.
pub(super) fn validate(expr: &Expression) -> Result<()> {
    fn check(e: &Expression, allowed: bool, found: &mut bool) -> Result<()> {
        match e {
            Expression::Field(_, c) => condition(c, allowed, found)?,
            Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
                let conjunct = matches!(e, Expression::And(_))
                    || (matches!(e, Expression::Or(_)) && children.len() == 1);
                for child in children {
                    check(child, allowed && conjunct, found)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn condition(c: &Condition, allowed: bool, found: &mut bool) -> Result<()> {
        match c {
            Condition::Near(_) => {
                if !allowed {
                    return Err(Error::bad_value("geo $near must be top-level expr"));
                }
                if *found {
                    return Err(Error::bad_value("Too many geoNear expressions"));
                }
                *found = true;
            }
            Condition::Not(child) | Condition::ElemValue(child) => condition(child, false, found)?,
            Condition::ElemObject(expr) => check(expr, false, found)?,
            Condition::And(children) | Condition::In(children) => {
                for child in children {
                    condition(child, false, found)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    check(expr, true, &mut false)
}
