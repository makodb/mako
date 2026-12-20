//! Render the bounds chosen by the identifier planner, retaining BSON types.
use super::*;
use crate::index_bounds::Bounds;
use bson::{doc, FieldPath};
use std::collections::BTreeMap;

impl Query {
    // Preserve raw BSON for binary bounds and associate locale-specific
    // endpoints with their actual comparison keys.
    fn explain_values(&self, field: &[u8], hashed: bool) -> Result<BTreeMap<Vec<u8>, Bson>> {
        let mut values = BTreeMap::new();
        collect_expression(&self.root, &mut values, field, hashed)?;
        if !crate::collation::simple() {
            for value in values.values().cloned().collect::<Vec<_>>() {
                let key = crate::collation::comparison_value(&value)?;
                values.insert(crate::ordered_key::encode(&key)?, key);
            }
        }
        Ok(values)
    }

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
            let mut values = self.explain_values(field.name.as_bytes(), field.hashed)?;
            if self
                .near()
                .is_some_and(|(path, _)| path.join_names(".") == field.name)
            {
                for interval in &field.logical.intervals {
                    for endpoint in [&interval.lower, &interval.upper] {
                        if let Some(value) = crate::ordered_key::cell_value(&endpoint.key) {
                            values.insert(endpoint.key.to_vec(), value);
                        }
                    }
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
                intervals.push(interval_text(&values, interval, backwards)?);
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
            let mut values = self.explain_values(name.as_bytes(), hashed)?;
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
            let low = endpoint(&values, &interval.lower, true)?;
            let high = endpoint(&values, &interval.upper, false)?;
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
        let mut values = self.explain_values(b"_id", false)?;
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
            intervals.push(interval_text(&values, interval, reverse)?);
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

fn endpoint(
    values: &BTreeMap<Vec<u8>, Bson>,
    point: &crate::index_bounds::Endpoint,
    lower: bool,
) -> Result<(Bson, bool)> {
    if let Some(value) = values.get(point.key.as_ref()) {
        return Ok((value.clone(), point.inclusive));
    }
    // Type-only endpoints delimit a whole BSON bracket. Its upper
    // edge can be inclusive (booleans) or the next type (strings).
    for value in values.values() {
        let rank = crate::compare::rank(value);
        let tag = (rank + if lower { 2 } else { 3 }) as u8;
        if let Some((low, high, inclusive)) = crate::clustered::scan::bracket(value) {
            // Secondary scans expand bare type prefixes to their first
            // complete BSON keys before joining compound components.
            let edge = if lower {
                (low, true)
            } else {
                (high, inclusive)
            };
            if point.key.as_ref() == [tag]
                || point.key.as_ref() == crate::ordered_key::encode(&edge.0)?
            {
                return Ok(edge);
            }
        }
    }
    Err(Error::unsupported("cannot render this index endpoint"))
}

fn interval_text(
    values: &BTreeMap<Vec<u8>, Bson>,
    interval: &crate::index_bounds::Interval,
    reverse: bool,
) -> Result<Bson> {
    let low = endpoint(values, &interval.lower, true)?;
    let high = endpoint(values, &interval.upper, false)?;
    let ((start, left), (end, right)) = if reverse { (high, low) } else { (low, high) };
    let mut text = vec![if left { b'[' } else { b'(' }];
    let render = |text: &mut Vec<u8>, value: &Bson| {
        if !crate::collation::simple() {
            if let Some(bytes) = value.as_string_bytes() {
                text.extend_from_slice(b"CollationKey(0x");
                text.extend_from_slice(crate::collation::key_hex(bytes).as_bytes());
                text.push(b')');
                return Ok(());
            }
        }
        crate::bson_diagnostic::value(text, value)
    };
    render(&mut text, &start)?;
    text.extend_from_slice(b", ");
    render(&mut text, &end)?;
    text.push(if right { b']' } else { b')' });
    Ok(match String::from_utf8(text) {
        Ok(value) => Bson::String(value),
        Err(error) => Bson::RawString(error.into_bytes()),
    })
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
        Expression::Computed(expr) if !hashed => {
            if let Some((path, _, bound)) = expr.index_comparison() {
                if path.join_names(".").as_bytes() == field.as_ref() {
                    values
                        .entry(crate::ordered_key::encode(&bound)?)
                        .or_insert(bound);
                }
            }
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
        Condition::Not(child) | Condition::ElemValue(child) => {
            collect_condition(child, values, hashed)?
        }
        Condition::Types(types) if !hashed => {
            // Ordered type prefixes expand to first or last complete BSON
            // keys. The upper edge can be the next type's exclusive minimum.
            for &(code, rank) in super::bounds::TYPE_RANKS {
                if !types.matches_code(code) {
                    continue;
                }
                for (offset, lower) in [(2, true), (3, false)] {
                    if let Some((v, _)) =
                        crate::secondary_type_bounds::type_edge((rank + offset) as u8, lower)
                    {
                        values.entry(crate::ordered_key::encode(&v)?).or_insert(v);
                    }
                }
            }
        }
        Condition::Regex(regex) if !hashed => {
            let literal = Bson::RegularExpression(regex.bson());
            values
                .entry(crate::ordered_key::encode(&literal)?)
                .or_insert(literal);
            for bytes in regex.index_strings() {
                values
                    .entry(crate::ordered_key::string_boundary(&bytes))
                    .or_insert_with(|| Bson::from_string_bytes(bytes));
            }
        }
        Condition::Compare(_, value) if hashed => {
            let value = crate::expression::hashed_index_key(value)?;
            values
                .entry(crate::ordered_key::encode(&value)?)
                .or_insert(value);
        }
        Condition::Compare(_, value) | Condition::Internal(_, value) => {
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
