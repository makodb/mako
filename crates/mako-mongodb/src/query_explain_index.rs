//! Render the bounds chosen by the identifier planner, retaining BSON types.
use super::*;
use crate::index_bounds::Bounds;
use bson::doc;
use std::collections::BTreeMap;

impl Query {
    pub fn explain_identifier_plan(
        &self,
        bounds: Option<&Bounds>,
        reverse: bool,
    ) -> Result<Document> {
        let all = Bounds::all();
        let selected = bounds.unwrap_or(&all);
        let mut values = BTreeMap::new();
        collect_expression(&self.root, &mut values)?;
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

fn collect_expression(value: &Expression, values: &mut BTreeMap<Vec<u8>, Bson>) -> Result<()> {
    match value {
        Expression::And(children) | Expression::Or(children) | Expression::Nor(children) => {
            for child in children {
                collect_expression(child, values)?;
            }
        }
        Expression::Field(path, condition) if path.as_ref() == ["_id"] => {
            collect_condition(condition, values)?;
        }
        _ => (),
    }
    Ok(())
}

fn collect_condition(value: &Condition, values: &mut BTreeMap<Vec<u8>, Bson>) -> Result<()> {
    crate::session_cache::check_interrupt()?;
    match value {
        Condition::And(children) | Condition::In(children) => {
            for child in children {
                collect_condition(child, values)?;
            }
        }
        Condition::Not(child) => collect_condition(child, values)?,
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
