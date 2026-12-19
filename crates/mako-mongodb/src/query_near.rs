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
