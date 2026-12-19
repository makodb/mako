//! Render the bounds chosen by the identifier planner, retaining BSON types.
use super::*;
use crate::index_bounds::Bounds;
use bson::{doc, FieldPath};
use std::collections::BTreeMap;

impl Query {
    /// Index residuals use true leaves for clauses already checked by bounds.
    /// Remove those neutral leaves without reoptimizing computed expressions.
    pub fn simplify_explain_residual(&mut self) {
        fn compact(value: Expression) -> Expression {
            match value {
                Expression::And(children) => {
                    let mut children: Vec<_> = children
                        .into_iter()
                        .map(compact)
                        .filter(|child| !matches!(child, Expression::Always(true)))
                        .collect();
                    match children.len() {
                        0 => Expression::Always(true),
                        1 => children.pop().unwrap(),
                        _ => Expression::And(children),
                    }
                }
                Expression::Or(children) => {
                    let mut children: Vec<_> = children
                        .into_iter()
                        .map(compact)
                        .filter(|child| !matches!(child, Expression::Always(false)))
                        .collect();
                    match children.len() {
                        0 => Expression::Always(false),
                        1 => children.pop().unwrap(),
                        _ => Expression::Or(children),
                    }
                }
                value => value,
            }
        }
        self.root =
            compact(std::mem::replace(&mut self.root, Expression::Always(false))).normalize();
    }

    pub fn explain_secondary_bounds(
        &self,
        plan: &crate::secondary_bounds::Plan,
        reverse: bool,
    ) -> Result<Document> {
        let mut result = Document::new();
        for field in &plan.components {
            let mut values = BTreeMap::new();
            collect_expression(&self.root, &mut values, field.name.as_bytes(), field.hashed)?;
            for value in [
                Bson::MinKey,
                Bson::MaxKey,
                Bson::Null,
                Bson::Undefined,
                Bson::Double(f64::NEG_INFINITY),
                Bson::Double(f64::INFINITY),
            ] {
                values
                    .entry(crate::ordered_key::encode(&value)?)
                    .or_insert(value);
            }
            if field.hashed {
                let value = crate::expression::hashed_index_key(&Bson::Null)?;
                values
                    .entry(crate::ordered_key::encode(&value)?)
                    .or_insert(value);
            }
            let backwards = reverse != field.descending;
            let mut intervals = Vec::new();
            for interval in &field.logical.intervals {
                crate::session_cache::check_interrupt()?;
                let (start, end) = if backwards {
                    (&interval.upper, &interval.lower)
                } else {
                    (&interval.lower, &interval.upper)
                };
                let mut text = vec![if start.inclusive { b'[' } else { b'(' }];
                for (position, endpoint) in [start, end].into_iter().enumerate() {
                    if position != 0 {
                        text.extend_from_slice(b", ");
                    }
                    let value = values.get(endpoint.key.as_ref()).ok_or_else(|| {
                        Error::unsupported(
                            "explain rendering for this secondary bound is not implemented",
                        )
                    })?;
                    crate::bson_diagnostic::value(&mut text, value)?;
                }
                text.push(if end.inclusive { b']' } else { b')' });
                intervals.push(match String::from_utf8(text) {
                    Ok(value) => Bson::String(value),
                    Err(error) => Bson::RawString(error.into_bytes()),
                });
            }
            if backwards {
                intervals.reverse();
            }
            result.insert(field.name.clone(), intervals);
        }
        Ok(result)
    }

    /// COUNT_SCAN exposes the original BSON endpoints instead of the text
    /// intervals used by IXSCAN. Preserve the index direction for each field.
    pub(crate) fn explain_count_bounds(
        &self,
        bounds: &Bounds,
        plan: Option<&crate::secondary_bounds::Plan>,
    ) -> Result<Document> {
        let mut start = Document::new();
        let mut end = Document::new();
        let mut left = true;
        let mut right = true;
        let mut append = |name: &bson::FieldName,
                          bounds: &Bounds,
                          hashed: bool,
                          descending: bool|
         -> Result<()> {
            let [interval] = bounds.intervals.as_slice() else {
                return Err(Error::unsupported("count scan needs a single interval"));
            };
            let mut values = BTreeMap::new();
            collect_expression(&self.root, &mut values, name.as_bytes(), hashed)?;
            if !crate::collation::simple() {
                for value in values.values().cloned().collect::<Vec<_>>() {
                    let key = crate::collation::comparison_value(&value)?;
                    values.insert(crate::ordered_key::encode(&key)?, key);
                }
            }
            for value in [
                Bson::MinKey,
                Bson::MaxKey,
                Bson::Null,
                Bson::Undefined,
                Bson::Double(f64::NEG_INFINITY),
                Bson::Double(f64::INFINITY),
            ] {
                values
                    .entry(crate::ordered_key::encode(&value)?)
                    .or_insert(value);
            }
            let endpoint = |point: &crate::index_bounds::Endpoint,
                            lower: bool|
             -> Result<(Bson, bool)> {
                if let Some(value) = values.get(point.key.as_ref()) {
                    return Ok((value.clone(), point.inclusive));
                }
                // Type-only endpoints delimit a whole BSON bracket. Its upper
                // edge can be inclusive (booleans) or the next type (strings).
                for value in values.values() {
                    let rank = crate::compare::rank(value);
                    let tag = (rank + if lower { 2 } else { 3 }) as u8;
                    if point.key.as_ref() == [tag] {
                        if let Some((low, high, inclusive)) = crate::clustered::scan::bracket(value)
                        {
                            return Ok(if lower {
                                (low, true)
                            } else {
                                (high, inclusive)
                            });
                        }
                    }
                }
                Err(Error::unsupported("cannot render this count scan endpoint"))
            };
            let low = endpoint(&interval.lower, true)?;
            let high = endpoint(&interval.upper, false)?;
            let ((a, inclusive_a), (b, inclusive_b)) =
                if descending { (high, low) } else { (low, high) };
            // At an exclusive compound boundary skip all keys sharing
            // that prefix, even when the next component runs backwards.
            start.insert(name, if left { a.clone() } else { b.clone() });
            end.insert(name, if right { b } else { a });
            left &= inclusive_a;
            right &= inclusive_b;
            Ok(())
        };
        if let Some(plan) = plan {
            for field in &plan.components {
                append(&field.name, &field.logical, field.hashed, field.descending)?;
            }
        } else {
            append(&"_id".into(), bounds, false, false)?;
        }
        Ok(doc! {"startKey":start,"startKeyInclusive":left,"endKey":end,"endKeyInclusive":right})
    }

    pub fn explain_identifier_plan(
        &self,
        bounds: Option<&Bounds>,
        reverse: bool,
    ) -> Result<Document> {
        let all = Bounds::all();
        let selected = bounds.unwrap_or(&all);
        let mut values = BTreeMap::new();
        collect_expression(&self.root, &mut values, "_id", false)?;
        for value in [
            Bson::MinKey,
            Bson::MaxKey,
            Bson::Double(f64::NEG_INFINITY),
            Bson::Double(f64::INFINITY),
        ] {
            values
                .entry(crate::ordered_key::encode(&value)?)
                .or_insert(value);
        }
        let mut intervals = Vec::with_capacity(selected.intervals.len());
        for interval in &selected.intervals {
            crate::session_cache::check_interrupt()?;
            let (start, end) = if reverse {
                (&interval.upper, &interval.lower)
            } else {
                (&interval.lower, &interval.upper)
            };
            let mut text = vec![if start.inclusive { b'[' } else { b'(' }];
            for (index, endpoint) in [start, end].into_iter().enumerate() {
                if index != 0 {
                    text.extend_from_slice(b", ");
                }
                let value = values.get(endpoint.key.as_ref()).ok_or_else(|| {
                    Error::unsupported(
                        "explain rendering for this identifier bound is not implemented",
                    )
                })?;
                crate::bson_diagnostic::value(&mut text, value)?;
            }
            text.push(if end.inclusive { b']' } else { b')' });
            intervals.push(match String::from_utf8(text) {
                Ok(value) => Bson::String(value),
                Err(error) => Bson::RawString(error.into_bytes()),
            });
        }
        if reverse {
            intervals.reverse();
        }
        let mut plan = crate::explain::identifier_fetch(doc! {"_id":intervals}, reverse);
        let filter = if bounds.is_some() {
            self.identifier_residual().explain_filter()?
        } else {
            self.explain_filter()?
        };
        if !filter.is_empty() {
            plan.insert("filter", filter);
        }
        Ok(plan)
    }
}

fn collect_expression(
    value: &Expression,
    values: &mut BTreeMap<Vec<u8>, Bson>,
    field: impl AsRef<[u8]> + Copy,
    hashed: bool,
) -> Result<()> {
    match value {
        Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
            for child in children {
                collect_expression(child, values, field, hashed)?;
            }
        }
        Expression::Field(path, condition) if path.join_names(".").as_bytes() == field.as_ref() => {
            collect_condition(condition, values, hashed)?;
        }
        _ => (),
    }
    Ok(())
}

fn collect_condition(
    value: &Condition,
    values: &mut BTreeMap<Vec<u8>, Bson>,
    hashed: bool,
) -> Result<()> {
    crate::session_cache::check_interrupt()?;
    match value {
        Condition::And(children) | Condition::In(children) => {
            for child in children {
                collect_condition(child, values, hashed)?;
            }
        }
        Condition::Not(child) => collect_condition(child, values, hashed)?,
        Condition::Compare(_, value) if hashed => {
            let value = crate::expression::hashed_index_key(value)?;
            values
                .entry(crate::ordered_key::encode(&value)?)
                .or_insert(value);
        }
        Condition::Compare(_, value) => {
            values
                .entry(crate::ordered_key::encode(value)?)
                .or_insert_with(|| value.clone());
            if let Bson::Array(array) = value {
                let first = array.first().unwrap_or(&Bson::Undefined);
                values
                    .entry(crate::ordered_key::encode(first)?)
                    .or_insert_with(|| first.clone());
            }
        }
        _ => (),
    }
    Ok(())
}
