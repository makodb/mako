//! Inclusive value bounds on a single ascending numeric or date field.
use super::invalid;
use crate::{
    aggregate::window::{kind, numeric},
    arithmetic::{Arithmetic, Total},
    error::{Error, Result},
    expression::{add_millis, field_path, time_unit, Context, Expression},
    expression_value::Value,
    key::{compare_numbers, numeric_integer},
};
use bson::{Bson, DateTime, Document};
use mako_mongodb_calendar::{TimeZone, Unit};
use std::cmp::Ordering;

enum Edge {
    Unbounded,
    Current,
    Offset(Bson, Option<i64>),
}

impl Edge {
    fn parse(raw: &Bson, dated: bool, context: &Context) -> Result<Self> {
        if let Some(bytes) = raw.as_string_bytes() {
            return match bytes {
                b"unbounded" => Ok(Self::Unbounded),
                b"current" => Ok(Self::Current),
                _ => Err(invalid(
                    "Window bounds must be 'unbounded', 'current', or a number.",
                )),
            };
        }
        let expr = Expression::parse(raw, context)?.optimize()?;
        if !expr.is_constant() {
            return Err(invalid("Window bounds expression must be a constant."));
        }
        let value = expr.evaluate(&Value::object(Vec::new()), None)?;
        let scalar = value
            .as_ref()
            .and_then(Value::scalar)
            .unwrap_or(&Bson::Null);
        if dated {
            let n = numeric_integer(scalar)?
                .ok_or_else(|| invalid("With 'unit', range-based bounds must be an integer"))?;
            return Ok(Self::Offset(scalar.clone(), Some(n)));
        }
        if !numeric(scalar) {
            return Err(invalid("Range-based bounds expression must be a number"));
        }
        Ok(Self::Offset(scalar.clone(), None))
    }

    fn offset(&self) -> Option<&Bson> {
        match self {
            Self::Current => Some(&Bson::Int32(0)),
            Self::Unbounded => None,
            Self::Offset(value, _) => Some(value),
        }
    }

    fn index(&self, keys: &[Bson], row: usize, unit: Option<Unit>, upper: bool) -> Result<usize> {
        let (offset, amount) = match self {
            Self::Unbounded => return Ok(if upper { keys.len() } else { 0 }),
            // A current edge stops at this row. An offset of zero compares
            // the sort values and can include adjacent rows with equal keys.
            Self::Current => return Ok(row + usize::from(upper)),
            Self::Offset(value, amount) => (value, amount),
        };
        let target = if let Some(unit) = unit {
            let date = keys[row].as_datetime().expect("validated time key");
            let amount = amount.expect("validated time interval");
            let millis = add_millis(date.timestamp_millis(), unit, amount, &TimeZone::utc())?;
            Bson::DateTime(DateTime::from_millis(millis))
        } else {
            let mut sum = Total::new(Arithmetic::Add);
            sum.add(&keys[row])?;
            sum.add(offset)?;
            sum.value()
        };
        // Binary search separately for the first included row and the
        // first row past the inclusive upper edge.
        let (mut begin, mut end) = (0, keys.len());
        while begin < end {
            let middle = begin + (end - begin) / 2;
            let order = crate::compare::compare(&keys[middle], &target)?;
            if order == Ordering::Less || (upper && order == Ordering::Equal) {
                begin = middle + 1;
            } else {
                end = middle;
            }
        }
        Ok(begin)
    }
}

pub(super) struct Range {
    lower: Edge,
    upper: Edge,
    unit: Option<Unit>,
    key: Expression,
}

impl Range {
    pub(super) fn describe(&self) -> Vec<Bson> {
        [&self.lower, &self.upper]
            .map(|edge| match edge {
                Edge::Unbounded => Bson::from("unbounded"),
                Edge::Current => Bson::from("current"),
                Edge::Offset(value, _) => value.clone(),
            })
            .into()
    }

    pub(super) fn parse(
        window: &Document,
        sort: Option<&Document>,
        context: &Context,
    ) -> Result<Self> {
        if window.keys().any(|name| name != "range" && name != "unit") {
            return Err(invalid(
                "'window' field that specifies range cannot have other fields besides 'unit'",
            ));
        }
        let raw = window.get("range").unwrap();
        let Some(bounds) = raw.as_array().filter(|v| v.len() == 2) else {
            let mut error = b"Window bounds must be a 2-element array: range: ".to_vec();
            crate::bson_diagnostic::value(&mut error, raw)?;
            return Err(Error::from_bytes(9, "FailedToParse", error));
        };
        let unit = window.get("unit");
        let lower = Edge::parse(&bounds[0], unit.is_some(), context)?;
        let upper = Edge::parse(&bounds[1], unit.is_some(), context)?;
        if let (Some(lo), Some(hi)) = (lower.offset(), upper.offset()) {
            if compare_numbers(lo, hi)? == Ordering::Greater {
                let render = |n: &Bson| match n {
                    Bson::Double(n) => crate::bson_diagnostic::stream_double(*n),
                    _ => n.to_string(),
                };
                return Err(Error::new(
                    5339900,
                    "Location5339900",
                    format!(
                        "Lower bound must not exceed upper bound: [{}, {}]",
                        render(lo),
                        render(hi)
                    ),
                ));
            }
        }
        let unit = unit
            .map(|raw| {
                let name = raw
                    .as_string_bytes()
                    .ok_or_else(|| invalid("'unit' must be a string"))?;
                time_unit(name).ok_or_else(|| {
                    Error::from_bytes(
                        9,
                        "FailedToParse",
                        [b"unknown time unit value: ".as_slice(), name].concat(),
                    )
                })
            })
            .transpose()?;
        let by = sort.filter(|doc| doc.len() == 1).ok_or_else(|| {
            Error::new(
                5339902,
                "Location5339902",
                "Range-based bounds require sortBy a single field",
            )
        })?;
        let (name, direction) = by.iter().next().unwrap();
        if numeric_integer(direction)? == Some(-1) {
            return Err(Error::new(
                8947401,
                "Location8947401",
                "Range-based bounds require an ascending sortBy",
            ));
        }
        Ok(Self {
            lower,
            upper,
            unit,
            key: Expression::field(field_path(name)?),
        })
    }

    pub(super) fn read_key(&self, row: &Value) -> Result<Bson> {
        let key = self.key.evaluate(row, None)?.unwrap_or_else(Value::missing);
        let value = match (self.unit, key.scalar()) {
            (Some(_), Some(d @ Bson::DateTime(_))) => d,
            (Some(_), _) => {
                return Err(Error::new(
                    5429513,
                    "Location5429513",
                    format!(
                        "Invalid range: Expected the sortBy field to be a Date, but it was {}",
                        kind(&key)
                    ),
                ));
            }
            (None, Some(Bson::DateTime(_))) => {
                return Err(Error::new(
                    5429413,
                    "Location5429413",
                    "Invalid range: For windows that involve date or time ranges, a unit must be provided.",
                ));
            }
            (None, Some(n)) if numeric(n) => n,
            (None, _) => {
                return Err(Error::new(
                    5429414,
                    "Location5429414",
                    format!(
                        "Invalid range: Expected the sortBy field to be a number, but it was {}",
                        kind(&key)
                    ),
                ));
            }
        };
        Ok(value.clone())
    }

    pub(super) fn prefix(&self) -> bool {
        matches!(self.lower, Edge::Unbounded)
    }

    pub(super) fn ready(&self, keys: &[Bson], row: usize) -> Result<bool> {
        // Zero includes ties, while "current" selects exactly this row.
        // A finite value edge needs the first key beyond that edge.
        match self.upper {
            Edge::Current => Ok(true),
            Edge::Unbounded => Ok(false),
            Edge::Offset(..) => Ok(self.upper.index(keys, row, self.unit, true)? < keys.len()),
        }
    }

    pub(super) fn span(&self, keys: &[Bson], row: usize) -> Result<(usize, usize)> {
        let start = self.lower.index(keys, row, self.unit, false)?;
        let end = self.upper.index(keys, row, self.unit, true)?;
        Ok((start, end.max(start)))
    }
}
