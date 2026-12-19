//! Removable quantiles and sets keep the current frame in value order.
//! A running percentile uses the group digest instead. In particular, a
//! moving frame retains non-finite observations that the digest may skip.
use crate::{
    error::Result, expression::compare_values, expression_value::Value, quantile::numeric,
    session_cache::check_interrupt,
};
use bson::Bson;
use std::cmp::Ordering;

pub(super) enum Ordered {
    Set(Vec<Value>),
    Quantiles {
        numbers: Vec<f64>,
        probabilities: Vec<f64>,
        median: bool,
    },
}

impl Ordered {
    pub(super) fn quantiles(probabilities: &[f64], median: bool) -> Self {
        Self::Quantiles {
            numbers: Vec::new(),
            probabilities: probabilities.to_vec(),
            median,
        }
    }

    pub(super) fn entry_size(&self) -> usize {
        match self {
            Self::Set(_) => std::mem::size_of::<Value>(),
            Self::Quantiles { .. } => std::mem::size_of::<f64>(),
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Set(entries) => entries.clear(),
            Self::Quantiles { numbers, .. } => numbers.clear(),
        }
    }

    fn change(&mut self, value: &Value, insert: bool) -> Result<()> {
        match self {
            Self::Set(entries) => {
                if value.is_missing() {
                    return Ok(());
                }
                let (mut left, mut right) = (0, entries.len());
                while left < right {
                    let mid = left + (right - left) / 2;
                    let order = compare_values(&entries[mid], value)?;
                    if order == Ordering::Less || (insert && order == Ordering::Equal) {
                        left = mid + 1;
                    } else {
                        right = mid;
                    }
                }
                // Insert after equal values and remove the oldest one. This
                // preserves the BSON tag of the first remaining representative.
                if insert {
                    entries.insert(left, value.clone());
                } else {
                    entries.remove(left);
                }
            }
            Self::Quantiles { numbers, .. } => {
                if let Some(number) = value.scalar().and_then(numeric) {
                    if insert {
                        let i = numbers
                            .partition_point(|x| number.partial_cmp(x) != Some(Ordering::Less));
                        numbers.insert(i, number);
                    } else {
                        let i = numbers.partition_point(|x| *x < number);
                        if i < numbers.len() {
                            numbers.remove(i);
                        } else if let Some(index) = numbers.iter().position(|x| x.is_nan()) {
                            numbers.remove(index);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn update(
        &mut self,
        removed: &[Option<Value>],
        added: &[Option<Value>],
        range: bool,
    ) -> Result<Value> {
        let changes = if range {
            [(added, true), (removed, false)]
        } else {
            [(removed, false), (added, true)]
        };
        for (values, insert) in changes {
            for value in values.iter().flatten() {
                check_interrupt()?;
                self.change(value, insert)?;
            }
        }
        match self {
            Self::Set(entries) => {
                let mut result = Vec::new();
                for entry in entries {
                    check_interrupt()?;
                    if let Some(previous) = result.last() {
                        if compare_values(previous, entry)? == Ordering::Equal {
                            continue;
                        }
                    }
                    result.push(entry.clone());
                }
                Ok(Value::array(result))
            }
            Self::Quantiles {
                numbers,
                probabilities,
                median,
            } => {
                let quantile = |p: f64| {
                    let index = ((p * numbers.len() as f64).ceil() as usize).saturating_sub(1);
                    Value::from_bson(numbers.get(index).copied().map_or(Bson::Null, Bson::Double))
                };
                if *median {
                    quantile(0.5)
                } else {
                    Ok(Value::array(
                        probabilities
                            .iter()
                            .copied()
                            .map(quantile)
                            .collect::<Result<_>>()?,
                    ))
                }
            }
        }
    }
}
