//! Redaction removes fields, objects and array elements. Only predicates
//! that cannot become true because of such removal may reject input early.
//! The original match is always evaluated again on the redacted value.
use super::{Bson, Condition, Expression, Query};

impl Query {
    pub(crate) fn before_redaction(&self) -> Option<Self> {
        let root = safe(&self.root)?;
        Some(Self {
            root,
            literal_id: self.literal_id,
            classic_group: false,
        })
    }
}

fn safe(e: &Expression) -> Option<Expression> {
    match e {
        Expression::And(parts) => {
            let mut kept = parts.iter().filter_map(safe).collect::<Vec<_>>();
            match kept.len() {
                0 => None,
                1 => kept.pop(),
                _ => Some(Expression::And(kept)),
            }
        }
        // Every alternative must be safe. A disjunct with no surviving
        // predicate could otherwise exclude an entire class of matches.
        Expression::Or(parts) => Some(Expression::Or(
            parts.iter().map(safe).collect::<Option<_>>()?,
        )),
        Expression::Field(path, c)
            if !path.iter().any(|part| {
                !part.as_bytes().is_empty() && part.as_bytes().iter().all(u8::is_ascii_digit)
            }) =>
        {
            Some(Expression::Field(path.clone(), condition(c)?))
        }
        _ => None,
    }
}

fn condition(c: &Condition) -> Option<Condition> {
    match c {
        Condition::Compare(_, Bson::Null | Bson::Array(_) | Bson::Document(_)) => None,
        Condition::Compare(..)
        | Condition::Types(_)
        | Condition::Regex(_)
        | Condition::Modulo(_)
        | Condition::Bits(_) => Some(c.clone()),
        Condition::And(parts) => {
            let mut kept = parts.iter().filter_map(condition).collect::<Vec<_>>();
            match kept.len() {
                0 => None,
                1 => kept.pop(),
                _ => Some(Condition::And(kept)),
            }
        }
        Condition::In(options) => Some(Condition::In(
            options.iter().map(condition).collect::<Option<_>>()?,
        )),
        Condition::ElemObject(expr) => Some(Condition::ElemObject(Box::new(safe(expr)?))),
        Condition::ElemValue(value) => Some(Condition::ElemValue(Box::new(condition(value)?))),
        _ => None,
    }
}
