//! Trial eligibility and BSON-aware prefix ranking for FETCH/IXSCAN families.
use super::{secondary_assignments::Assignment, Condition, Expression, Query};
use crate::{
    collation::key as encode,
    error::Result,
    index_bounds::{Bounds, Endpoint},
    secondary_bounds::Plan,
    secondary_scan::Index,
};
use bson::Bson;
use std::collections::BTreeMap;

impl Query {
    pub(crate) fn secondary_fetch_plans(&self, index: &Index) -> Result<Vec<(Plan, u64, Query)>> {
        self.secondary_fetch_plans_inner(index, false)
    }

    pub(crate) fn secondary_read_fetch_plans(
        &self,
        index: &Index,
    ) -> Result<Vec<(Plan, u64, Query)>> {
        self.secondary_fetch_plans_inner(index, true)
    }

    fn secondary_fetch_plans_inner(
        &self,
        index: &Index,
        read: bool,
    ) -> Result<Vec<(Plan, u64, Query)>> {
        let plans = if read {
            self.secondary_read_trial_plans(index)?
        } else {
            self.secondary_trial_plans(index)?
        };
        if let Some(plans) = plans {
            return Ok(plans);
        }
        let mut score = 0;
        if let Some(assignments) = self.secondary_assignment_details(index)? {
            if assignments.len() == 1 {
                score = prefix_score(&assignments[0])?.unwrap_or(0);
            }
        }
        Ok(vec![(Plan::new(index, self)?, score, self.clone())])
    }

    pub(crate) fn secondary_trial_plans(
        &self,
        index: &Index,
    ) -> Result<Option<Vec<(Plan, u64, Query)>>> {
        // Computed residuals run on fetched documents during candidate trials,
        // including errors raised before an initial batch of size zero.
        self.secondary_trial_plans_inner(index, true, false)
    }

    /// Read cursors can compare a point bound with range bounds.
    /// Two point bounds may require RID-ordered self-intersection.
    pub(crate) fn secondary_read_trial_plans(
        &self,
        index: &Index,
    ) -> Result<Option<Vec<(Plan, u64, Query)>>> {
        self.secondary_trial_plans_inner(index, true, true)
    }

    pub(crate) fn count_secondary_trials(
        &self,
        index: &Index,
    ) -> Result<Option<Vec<(Plan, u64, Query)>>> {
        self.secondary_trial_plans_inner(index, true, false)
    }

    fn secondary_trial_plans_inner(
        &self,
        index: &Index,
        expressions: bool,
        read_point_range: bool,
    ) -> Result<Option<Vec<(Plan, u64, Query)>>> {
        // Ordinary multikey indexes keep inexact covered predicates on FETCH:
        // testing one array key would otherwise discard matching documents.
        // Scalar index-key filters and other solution trees need their own stages.
        if !index
            .paths
            .as_ref()
            .is_some_and(|paths| paths.iter().any(|path| !path.is_empty()))
            || !eligible_expression(&self.root, expressions)
        {
            return Ok(None);
        }
        let Some(assignments) = self.secondary_assignment_details(index)? else {
            return Ok(None);
        };
        if assignments.len() < 2 {
            return Ok(None);
        }
        // One point alternative can compete with range scans and a sort.
        // Two point alternatives may need a RID-ordered self-intersection.
        let without_self_intersection = (read_point_range
            || index.spec.contains_key("partialFilterExpression"))
            && assignments
                .iter()
                .filter(|assignment| {
                    assignment.fields.len() == 1 && assignment.fields.iter().all(single_point)
                })
                .count()
                < 2;
        let mut plans = Vec::with_capacity(assignments.len());
        for assignment in assignments {
            if assignment
                .fields
                .iter()
                .any(|field| field.intervals.is_empty())
                || !without_self_intersection
                    && assignment.fields.len() == 1
                    && assignment.fields.iter().all(single_point)
            {
                // Self-intersections assign only leading predicates. Their
                // scans can be RID-ordered only with a single-field index.
                // Empty bounds can change the solution tree to an EOF stage.
                return Ok(None);
            }
            let Some(score) = prefix_score(&assignment)? else {
                return Ok(None);
            };
            let filter = assignment.filter();
            plans.push((Plan::from_logical(index, assignment.fields)?, score, filter));
        }
        Ok(Some(plans))
    }
}

fn eligible_expression(value: &Expression, expressions: bool) -> bool {
    match value {
        Expression::And(children) => children
            .iter()
            .all(|child| eligible_expression(child, expressions)),
        Expression::Field(_, value) => eligible_condition(value),
        Expression::Always(true) => true,
        Expression::Computed(_) => expressions,
        _ => false,
    }
}

fn eligible_condition(value: &Condition) -> bool {
    match value {
        Condition::Internal(..) => false,
        Condition::Compare(_, _) => true,
        Condition::And(children) | Condition::In(children) => {
            children.iter().all(eligible_condition)
        }
        Condition::ElemValue(child) | Condition::Not(child) => eligible_condition(child),
        Condition::ElemObject(child) => eligible_expression(child, false),
        Condition::Size(_)
        | Condition::Exists
        | Condition::Modulo(_)
        | Condition::Types(_)
        | Condition::Bits(_)
        | Condition::Geo(_)
        | Condition::Near(_)
        | Condition::Regex(_)
        | Condition::Never => true,
    }
}

fn single_point(bounds: &Bounds) -> bool {
    bounds.intervals.len() == 1 && bounds.intervals[0].lower == bounds.intervals[0].upper
}

enum Operand<'a> {
    Literal(&'a Bson),
    RegexString,
}

impl Operand<'_> {
    fn element_type(&self) -> bson::spec::ElementType {
        match self {
            Self::Literal(value) => value.element_type(),
            Self::RegexString => bson::spec::ElementType::String,
        }
    }
}

fn operands<'a>(
    value: &'a Condition,
    values: &mut BTreeMap<Vec<u8>, Vec<Operand<'a>>>,
) -> Result<()> {
    match value {
        Condition::Compare(_, value) => {
            values
                .entry(encode(value)?)
                .or_default()
                .push(Operand::Literal(value));
            if let Bson::Array(array) = value {
                if let Some(first) = array.first() {
                    values
                        .entry(encode(first)?)
                        .or_default()
                        .push(Operand::Literal(first));
                }
            }
        }
        Condition::And(children) | Condition::In(children) => {
            for child in children {
                operands(child, values)?;
            }
        }
        Condition::ElemValue(child) | Condition::Not(child) => operands(child, values)?,
        Condition::Regex(regex) => {
            for interval in regex.identifier_bounds()?.intervals {
                for endpoint in [interval.lower, interval.upper] {
                    if endpoint.key.first() == Some(&17) && endpoint.key.len() > 1 {
                        values
                            .entry(endpoint.key.to_vec())
                            .or_default()
                            .push(Operand::RegexString);
                    }
                }
            }
        }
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
    values: &BTreeMap<Vec<u8>, Vec<Operand<'_>>>,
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
        !operand_extreme(&left[0], lower, true)? && !operand_extreme(&right[0], upper, false)?,
    ))
}

fn operand_extreme(value: &Operand<'_>, endpoint: &Endpoint, lower: bool) -> Result<bool> {
    match value {
        Operand::Literal(value) => extreme(value, endpoint, lower),
        Operand::RegexString => Ok(lower
            && endpoint.inclusive
            && endpoint.key.as_ref() == crate::ordered_key::string_boundary(&[])),
    }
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
        Bson::Array(value) => value.is_empty() && endpoint.inclusive == lower,
        _ => true,
    })
}
