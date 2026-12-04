//! Single equality plans after empty membership branches disappear.
use super::*;

impl Query {
    /// Inspect the filter without rewriting it or folding computed predicates.
    /// A contradictory range or constant expression can still retain a scan.
    pub fn canonical_point_id(&self) -> Option<&Bson> {
        match expression(&self.root) {
            Shape::Equality(value) if eligible(value) => Some(value),
            _ => None,
        }
    }
}

pub(super) fn eligible(value: &Bson) -> bool {
    matches!(
        value,
        Bson::Int32(_)
            | Bson::Int64(_)
            | Bson::Double(_)
            | Bson::Decimal128(_)
            | Bson::String(_)
            | Bson::RawString(_)
            | Bson::Document(_)
            | Bson::Binary(_)
            | Bson::ObjectId(_)
            | Bson::Boolean(_)
            | Bson::DateTime(_)
            | Bson::Timestamp(_)
            | Bson::JavaScriptCode(_)
            | Bson::JavaScriptCodeWithScope(_)
            | Bson::MinKey
            | Bson::MaxKey
    )
}

enum Shape<'a> {
    Empty,
    Equality(&'a Bson),
    Other,
}

fn conjunction<'a>(children: impl Iterator<Item = Shape<'a>>) -> Shape<'a> {
    let mut result = None;
    for child in children {
        if matches!(child, Shape::Empty) {
            return Shape::Empty;
        }
        result = Some(if result.is_none() {
            child
        } else {
            Shape::Other
        });
    }
    result.unwrap_or(Shape::Other)
}

fn condition(value: &Condition) -> Shape<'_> {
    match value {
        Condition::Never => Shape::Empty,
        Condition::In(children) if children.is_empty() => Shape::Empty,
        Condition::In(children) if children.len() == 1 => condition(&children[0]),
        Condition::And(children) => conjunction(children.iter().map(condition)),
        Condition::Compare(Comparison::Eq, value) => Shape::Equality(value),
        _ => Shape::Other,
    }
}

fn expression(value: &Expression) -> Shape<'_> {
    match value {
        Expression::Always(false) => Shape::Empty,
        Expression::And(children) => conjunction(children.iter().map(expression)),
        Expression::Or(children) => {
            let mut result = Shape::Empty;
            for child in children.iter().map(expression) {
                if !matches!(child, Shape::Empty) {
                    result = if matches!(result, Shape::Empty) {
                        child
                    } else {
                        Shape::Other
                    };
                }
            }
            result
        }
        Expression::Field(path, value) => match condition(value) {
            Shape::Equality(_) if path.as_ref() != ["_id"] => Shape::Other,
            shape => shape,
        },
        _ => Shape::Other,
    }
}
