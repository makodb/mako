//! Trial eligibility and BSON-aware prefix ranking for FETCH/IXSCAN families.
use super::{secondary_assignments::Assignment, Condition, Expression, Query};
use crate::{
    error::Result,
    index_bounds::{Bounds, Endpoint},
    ordered_key::encode,
    secondary_bounds::Plan,
    secondary_scan::Index,
};
use bson::Bson;
use std::collections::BTreeMap;

impl Query {
    pub(crate) fn secondary_trial_plans(&self, index: &Index) -> Result<Option<Vec<(Plan, u64)>>> {
        // Key-filter stages, expression error ordering, and intersection stages
        // require their own executors. Every predicate admitted here is either
        // exact on the index or safely rechecked by FETCH without a key filter.
        if !eligible_expression(&self.root) {
            return Ok(None);
        }
        let Some(assignments) = self.secondary_assignment_details(index)? else {
            return Ok(None);
        };
        if assignments.len() < 2 {
            return Ok(None);
        }
        let mut plans = Vec::with_capacity(assignments.len());
        for assignment in assignments {
            if assignment
                .fields
                .iter()
                .any(|field| field.intervals.is_empty())
                || assignment.fields.iter().all(single_point)
            {
                // Fully fixed keys can introduce RID-ordered intersections.
                // Empty bounds can change the solution tree to an EOF stage.
                return Ok(None);
            }
            let Some(score) = prefix_score(&assignment)? else {
                return Ok(None);
            };
            plans.push((Plan::from_logical(index, assignment.fields)?, score));
        }
        Ok(Some(plans))
    }
}

fn eligible_expression(value: &Expression) -> bool {
    match value {
        Expression::And(children) => children.iter().all(eligible_expression),
        Expression::Field(_, value) => eligible_condition(value),
        Expression::Always(true) => true,
        _ => false,
    }
}

fn eligible_condition(value: &Condition) -> bool {
    match value {
        Condition::Compare(_, value) => !matches!(
            value,
            Bson::Null
                | Bson::Undefined
                | Bson::Array(_)
                | Bson::MinKey
                | Bson::MaxKey
                | Bson::Symbol(_)
                | Bson::RegularExpression(_)
        ),
        Condition::And(children) | Condition::In(children) => {
            children.iter().all(eligible_condition)
        }
        Condition::ElemValue(child) => eligible_condition(child),
        Condition::ElemObject(child) => eligible_expression(child),
        Condition::Size(_) | Condition::Exists => true,
        _ => false,
    }
}

fn single_point(bounds: &Bounds) -> bool {
    bounds.intervals.len() == 1 && bounds.intervals[0].lower == bounds.intervals[0].upper
}

fn operands<'a>(value: &'a Condition, values: &mut BTreeMap<Vec<u8>, Vec<&'a Bson>>) -> Result<()> {
    match value {
        Condition::Compare(_, value) => values.entry(encode(value)?).or_default().push(value),
        Condition::And(children) | Condition::In(children) => {
            for child in children {
                operands(child, values)?;
            }
        }
        Condition::ElemValue(child) => operands(child, values)?,
        _ => (),
    }
    Ok(())
}

fn prefix_score(assignment: &Assignment) -> Result<Option<u64>> {
    let (mut single, mut points, mut closed, mut length) = (0, 0, 0, 0);
    for (bounds, predicates) in assignment.fields.iter().zip(&assignment.predicates) {
        if *bounds == Bounds::all() {
            break;
        }
        if length == single && single_point(bounds) {
            single += 1;
        }
        if length == points && bounds.intervals.iter().all(|i| i.lower == i.upper) {
            points += 1;
        }
        if length == closed {
            let mut values = BTreeMap::new();
            for predicate in predicates {
                operands(predicate, &mut values)?;
            }
            let mut all_closed = true;
            for interval in &bounds.intervals {
                if interval.lower == interval.upper {
                    continue;
                }
                let Some(is_closed) = closed_interval(&interval.lower, &interval.upper, &values)?
                else {
                    // Equal encoded numeric endpoints can originate from different
                    // BSON types. Do not guess the type of a merged endpoint.
                    return Ok(None);
                };
                all_closed &= is_closed;
            }
            if all_closed {
                closed += 1;
            }
        }
        length += 1;
    }
    Ok(Some(
        (single << 52)
            | (points << 40)
            | (closed << 28)
            | (length << 16)
            | (u16::MAX as u64 - assignment.fields.len() as u64),
    ))
}

fn closed_interval(
    lower: &Endpoint,
    upper: &Endpoint,
    values: &BTreeMap<Vec<u8>, Vec<&Bson>>,
) -> Result<Option<bool>> {
    let (Some(left), Some(right)) = (
        values.get(lower.key.as_ref()),
        values.get(upper.key.as_ref()),
    ) else {
        // An endpoint absent from the assigned operands is a generated type
        // boundary, which leaves the interval open for this heuristic.
        return Ok(Some(false));
    };
    if left
        .iter()
        .any(|v| v.element_type() != left[0].element_type())
        || right
            .iter()
            .any(|v| v.element_type() != right[0].element_type())
    {
        return Ok(None);
    }
    if left[0].element_type() != right[0].element_type() {
        return Ok(Some(false));
    }
    Ok(Some(
        !extreme(left[0], lower, true)? && !extreme(right[0], upper, false)?,
    ))
}

fn extreme(value: &Bson, endpoint: &Endpoint, lower: bool) -> Result<bool> {
    Ok(match value {
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            endpoint.inclusive
                && (endpoint.key.as_ref() == encode(&Bson::Double(f64::NEG_INFINITY))?
                    || endpoint.key.as_ref() == encode(&Bson::Double(f64::INFINITY))?
                    || lower && crate::compare::is_nan(value))
        }
        Bson::String(value) => lower && value.is_empty() && endpoint.inclusive,
        Bson::DateTime(value) => {
            endpoint.inclusive
                && value.timestamp_millis() == if lower { i64::MIN } else { i64::MAX }
        }
        Bson::Timestamp(value) => {
            endpoint.inclusive
                && (value.time, value.increment)
                    == if lower { (0, 0) } else { (u32::MAX, u32::MAX) }
        }
        Bson::ObjectId(value) => {
            endpoint.inclusive && value.bytes() == if lower { [0; 12] } else { [255; 12] }
        }
        Bson::Document(value) => value.is_empty() && endpoint.inclusive == lower,
        _ => true,
    })
}
