//! A bounded clustered scan can satisfy an _id sort even when an
//! ordinary index would require a blocking sort. The server selects
//! scan direction before it derives locale-independent record bounds.
use super::{Comparison, Condition, Expression, Query};
use bson::Bson;

pub(crate) fn strings(value: &Bson) -> bool {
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

// A clustered scan removes direct record comparisons from the residual
// predicate. Its numeric record order includes NaN before -Infinity, and
// even MinKey and MaxKey have their own type bracket. A secondary FETCH,
// a negation or an incompatible locale still uses normal matcher rules.
fn changes(op: Comparison, value: &Bson, same: bool) -> bool {
    match value {
        Bson::MinKey | Bson::MaxKey => !matches!(op, Comparison::Eq),
        v if same && crate::compare::rank(v) == 10 => match op {
            Comparison::Lt | Comparison::Lte => !crate::compare::is_nan(v),
            Comparison::Gt | Comparison::Gte => crate::compare::is_nan(v),
            Comparison::Eq => false,
        },
        _ => false,
    }
}

fn needs_field(condition: &Condition, same: bool) -> bool {
    match condition {
        Condition::And(children) => children.iter().any(|c| needs_field(c, same)),
        Condition::Compare(op, value) => changes(*op, value, same),
        _ => false,
    }
}

fn needs_range(expression: &Expression, same: bool) -> bool {
    match expression {
        Expression::And(children) => children.iter().any(|c| needs_range(c, same)),
        Expression::Field(path, condition) if path.as_ref() == ["_id"] => {
            needs_field(condition, same)
        }
        _ => false,
    }
}

fn bind_field(predicate: &mut Condition, same: bool) -> crate::error::Result<()> {
    use Comparison::*;
    match predicate {
        Condition::And(children) => {
            for child in children {
                bind_field(child, same)?;
            }
        }
        Condition::Compare(op, value) if changes(*op, value, same) => {
            *predicate = if matches!(value, Bson::MinKey | Bson::MaxKey) {
                match op {
                    Lt | Gt => Condition::Never,
                    Lte | Gte => Condition::Compare(Eq, value.clone()),
                    Eq => unreachable!(),
                }
            } else {
                let number =
                    Condition::Types(crate::predicate::Types::parse(&Bson::from("number"))?);
                let excluded = match op {
                    Lt => Some(Gte),
                    Lte => Some(Gt),
                    Gt => Some(Eq),
                    Gte => None,
                    Eq => unreachable!(),
                };
                match excluded {
                    Some(inverse) => Condition::And(vec![
                        number,
                        Condition::Not(Box::new(Condition::Compare(inverse, value.clone()))),
                    ]),
                    None => number,
                }
            };
        }
        _ => (),
    }
    Ok(())
}

fn bind_range(expression: &mut Expression, same: bool) -> crate::error::Result<()> {
    match expression {
        Expression::And(children) => {
            for child in children {
                bind_range(child, same)?;
            }
        }
        Expression::Field(path, condition) if path.as_ref() == ["_id"] => {
            bind_field(condition, same)?
        }
        _ => (),
    }
    Ok(())
}

impl Query {
    pub(crate) fn needs_record_comparison(&self) -> bool {
        needs_range(&self.root, crate::collation::matches_identifier())
    }

    pub(crate) fn bind_record_comparisons(&mut self) -> crate::error::Result<()> {
        bind_range(&mut self.root, crate::collation::matches_identifier())
    }
}
