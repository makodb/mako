//! A bounded clustered scan can satisfy an _id sort even when an
//! ordinary index would require a blocking sort. The server selects
//! scan direction before it derives locale-independent record bounds.
use super::{Comparison, Condition, Expression, Query};
use bson::Bson;

fn strings(value: &Bson) -> bool {
    match value {
        Bson::String(_) | Bson::Symbol(_) => true,
        Bson::Array(items) => items.iter().any(strings),
        Bson::Document(fields) => fields.values().any(strings),
        _ => false,
    }
}

fn positive(value: &Condition, equality_only: bool) -> bool {
    match value {
        Condition::Compare(op, operand) => {
            (!equality_only || matches!(op, Comparison::Eq))
                && (crate::collation::matches_identifier() || !strings(operand))
        }
        Condition::And(children) => children.iter().any(|child| positive(child, equality_only)),
        Condition::In(children) => {
            !children.is_empty() && children.iter().all(|child| positive(child, true))
        }
        _ => false,
    }
}

fn bounded(value: &Expression, equality_only: bool) -> bool {
    match value {
        Expression::Field(parts, predicate) if parts.as_ref() == ["_id"] => {
            positive(predicate, equality_only)
        }
        Expression::And(children) => children.iter().any(|child| bounded(child, equality_only)),
        Expression::Or(children) => {
            !children.is_empty() && children.iter().all(|child| bounded(child, true))
        }
        Expression::Computed(expr) if !equality_only => expr
            .identifier_comparison()
            .is_some_and(|(_, value)| crate::collation::matches_identifier() || !strings(&value)),
        _ => false,
    }
}

impl Query {
    pub(crate) fn has_clustered_range(&self) -> bool {
        bounded(&self.root, false)
    }
}
