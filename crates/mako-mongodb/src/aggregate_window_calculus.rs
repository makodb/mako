//! Window operators over measurements indexed by one numeric or date axis.
use super::{invalid, Bounds};
use crate::{
    aggregate::window::{kind, numeric},
    arithmetic::{nonfinite, Arithmetic, Binary, Total, WindowSum},
    command::bson_type_name,
    error::{Error, Result},
    expression::{field_path, time_unit, Context, Expression},
    expression_value::Value,
    session_cache::check_interrupt,
};
use bson::{Bson, Document};
use mako_mongodb_calendar::Unit;
use std::collections::VecDeque;

fn milliseconds(raw: &Bson) -> Result<i64> {
    let s = raw.as_string_bytes().ok_or_else(|| {
        invalid(format!(
            "unit' must be a string, but got {}",
            bson_type_name(raw)
        ))
    })?;
    match time_unit(s) {
        Some(Unit::Millisecond) => Ok(1),
        Some(Unit::Second) => Ok(1_000),
        Some(Unit::Minute) => Ok(60_000),
        Some(Unit::Hour) => Ok(3_600_000),
        Some(Unit::Day) => Ok(86_400_000),
        Some(Unit::Week) => Ok(604_800_000),
        Some(_) => Err(Error::new(
            5490710,
            "Location5490710",
            "unit must be 'week' or smaller",
        )),
        None => Err(Error::from_bytes(
            9,
            "FailedToParse",
            [b"unknown time unit value: ".as_slice(), s].concat(),
        )),
    }
}

struct Axes {
    input: Expression,
    sort: Expression,
    unit: Option<i64>,
}

enum Operation {
    Derivative {
        first: Option<Value>,
        last: Option<Value>,
    },
    Integral(Box<Integral>),
}

pub(super) struct Calculus {
    axes: Axes,
    operation: Operation,
}

impl Calculus {
    pub(super) fn parse(
        name: &str,
        operand: &Bson,
        spec: &Document,
        sort: Option<&Document>,
        context: &Context,
    ) -> Result<(Self, Bounds)> {
        let by = sort.ok_or_else(|| invalid(format!("{name} requires a sortBy")))?;
        if by.len() != 1 {
            return Err(invalid(format!("{name} requires a non-compound sortBy")));
        }
        let bounds = Bounds::parse(spec, sort, context)?;
        let Some(doc) = operand.as_document() else {
            let mut message = format!(
                "{name} expects an object, but got a {}: {name}: ",
                bson_type_name(operand)
            )
            .into_bytes();
            crate::bson_diagnostic::value(&mut message, operand)?;
            return Err(Error::from_bytes(9, "FailedToParse", message));
        };
        let mut input = None;
        let mut unit = None;
        for (field, value) in doc {
            match field.as_str() {
                Some("input") => input = Some(Expression::parse(value, context)?),
                Some("unit") => unit = Some(milliseconds(value)?),
                _ => return Err(invalid(format!("{name} got unexpected argument: {field}"))),
            }
        }
        let input =
            input.ok_or_else(|| invalid(format!("{name} requires an 'input' expression")))?;
        if name == "$derivative" && !spec.contains_key("window") {
            return Err(invalid("$derivative requires explicit window bounds"));
        }
        let sort = Expression::field(field_path(by.keys().next().unwrap())?);
        let operation = if name == "$integral" {
            Operation::Integral(Box::new(Integral::new()))
        } else {
            Operation::Derivative {
                first: None,
                last: None,
            }
        };
        Ok((
            Self {
                axes: Axes { input, sort, unit },
                operation,
            },
            bounds,
        ))
    }

    pub(super) fn expression(&mut self) -> &mut Expression {
        &mut self.axes.input
    }

    pub(super) fn entry_size(&self) -> usize {
        match self.operation {
            Operation::Derivative { .. } => 0,
            Operation::Integral(_) => std::mem::size_of::<Point>(),
        }
    }

    pub(super) fn clear(&mut self) {
        match &mut self.operation {
            Operation::Derivative { first, last } => {
                *first = None;
                *last = None;
            }
            Operation::Integral(state) => **state = Integral::new(),
        }
    }

    pub(super) fn push(&mut self, row: &Value, bounds: &Bounds) -> Result<Option<Value>> {
        match &mut self.operation {
            Operation::Derivative { first, last } => {
                if first.is_none() {
                    *first = Some(row.clone());
                }
                *last = Some(row.clone());
            }
            Operation::Integral(state) => state.add(&self.axes, row, true)?,
        }
        if matches!(bounds, Bounds::All) {
            return Ok(None);
        }
        let result = self.whole()?;
        if matches!(bounds, Bounds::Current) {
            self.clear();
        }
        Ok(Some(result))
    }

    pub(super) fn whole(&self) -> Result<Value> {
        match &self.operation {
            Operation::Derivative { first, last } => self
                .axes
                .slope(first.as_ref().unwrap(), last.as_ref().unwrap()),
            Operation::Integral(state) => state.value(self.axes.unit),
        }
    }

    pub(super) fn span(
        &mut self,
        rows: &[Option<Value>],
        (start, end): (usize, usize),
        (old_start, old_end): (usize, usize),
        prefix: bool,
    ) -> Result<Value> {
        match &mut self.operation {
            // A nonnumeric interior value does not affect an endpoint difference.
            Operation::Derivative { .. } => {
                if start == end {
                    return Ok(Value::null());
                }
                self.axes.slope(
                    rows[start].as_ref().unwrap(),
                    rows[end - 1].as_ref().unwrap(),
                )
            }
            Operation::Integral(state) => {
                for row in rows[old_end.max(start)..end].iter().flatten() {
                    check_interrupt()?;
                    state.add(&self.axes, row, prefix)?;
                }
                for _ in old_start..old_end.min(start) {
                    check_interrupt()?;
                    state.remove()?;
                }
                state.value(self.axes.unit)
            }
        }
    }
}

impl Axes {
    fn slope(&self, left: &Value, right: &Value) -> Result<Value> {
        let start = self.sort.evaluate(left, None)?;
        let end = self.sort.evaluate(right, None)?;
        let times = [
            start.as_ref().and_then(Value::scalar),
            end.as_ref().and_then(Value::scalar),
        ];
        let date = |t: &Option<&Bson>| matches!(t, Some(Bson::DateTime(_)));
        if self.unit.is_some() {
            if !times.iter().all(date) {
                return Err(Error::new(
                    5624900,
                    "Location5624900",
                    "$derivative with 'unit' expects the sortBy field to be a Date",
                ));
            }
        } else if times.iter().any(date) {
            return Err(Error::new(
                5624901,
                "Location5624901",
                "$derivative where the sortBy is a Date requires an 'unit'",
            ));
        } else if !times.iter().all(|x| x.is_some_and(numeric)) {
            return Err(Error::new(
                5624902,
                "Location5624902",
                "$derivative (with no 'unit') expects the sortBy field to be numeric",
            ));
        }
        let run = Binary::Subtract.apply(times[1].unwrap(), times[0].unwrap(), true)?;
        let a = self
            .input
            .evaluate(left, None)?
            .unwrap_or_else(Value::missing);
        let b = self
            .input
            .evaluate(right, None)?
            .unwrap_or_else(Value::missing);
        if a.is_nullish() || b.is_nullish() {
            return Err(Error::new(
                5624903,
                "Location5624903",
                "$derivative input must not be null or missing",
            ));
        }
        let left_date = matches!(a.scalar(), Some(Bson::DateTime(_)));
        let right_date = matches!(b.scalar(), Some(Bson::DateTime(_)));
        let valid_first = a.scalar().is_some_and(numeric) || (left_date && right_date);
        let valid_last = b.scalar().is_some_and(numeric) || right_date;
        if !valid_first || !valid_last {
            let last_type = if right_date { "Date" } else { kind(&b) };
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!("can't $subtract {} from {last_type}", kind(&a)),
            ));
        }
        let rise = Binary::Subtract.apply(b.scalar().unwrap(), a.scalar().unwrap(), true)?;
        if !numeric(&rise) {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "$divide only supports numeric types, not {} and {}",
                    bson_type_name(&rise),
                    bson_type_name(&run)
                ),
            ));
        }
        let result = match Binary::Divide.apply(&rise, &run, true) {
            Ok(n) => n,
            Err(error) if error.code == 2 => return Ok(Value::null()),
            Err(error) => return Err(error),
        };
        Value::from_bson(match self.unit {
            None => result,
            Some(ms) => combine(Arithmetic::Multiply, &result, &Bson::Int64(ms))?,
        })
    }
}

struct Point {
    x: Bson,
    y: Bson,
}

fn combine(operation: Arithmetic, a: &Bson, b: &Bson) -> Result<Bson> {
    let mut total = Total::new(operation);
    total.add(a)?;
    total.add(b)?;
    Ok(total.value())
}

impl Point {
    fn read(axes: &Axes, row: &Value) -> Result<Self> {
        let time = axes.sort.evaluate(row, None)?;
        let input = axes.input.evaluate(row, None)?;
        let Some(x) = time
            .as_ref()
            .and_then(Value::scalar)
            .filter(|x| numeric(x) || matches!(x, Bson::DateTime(_)))
        else {
            return Err(bad_point());
        };
        let Some(y) = input.as_ref().and_then(super::numeric) else {
            return Err(bad_point());
        };
        match (axes.unit, x) {
            (Some(_), Bson::DateTime(_)) => (),
            (Some(_), _) => {
                return Err(Error::new(
                    5423901,
                    "Location5423901",
                    "$integral with 'unit' expects the sortBy field to be a Date",
                ))
            }
            (None, Bson::DateTime(_)) => {
                return Err(Error::new(
                    5423902,
                    "Location5423902",
                    "$integral (with no 'unit') expects the sortBy field to be numeric",
                ))
            }
            _ => (),
        }
        Ok(Self {
            x: x.clone(),
            y: y.clone(),
        })
    }

    fn nan(&self) -> bool {
        nonfinite(&self.x).is_some_and(f64::is_nan) || nonfinite(&self.y).is_some_and(f64::is_nan)
    }

    fn area(&self, next: &Self) -> Result<Bson> {
        if self.nan() || next.nan() {
            return Ok(Bson::Int32(0));
        }
        let width = Binary::Subtract.apply(&next.x, &self.x, true)?;
        let heights = combine(Arithmetic::Add, &next.y, &self.y)?;
        let area = combine(Arithmetic::Multiply, &heights, &width)?;
        Binary::Divide.apply(&area, &Bson::Double(2.0), true)
    }
}

fn bad_point() -> Error {
    Error::new(5423900, "Location5423900",
        "The input value of $integral window function must be a vector of 2 value, the first value must be numeric or date type and the second must be numeric.")
}

struct Integral {
    points: VecDeque<Point>,
    sum: WindowSum,
    nan: usize,
}

impl Integral {
    fn new() -> Self {
        Self {
            points: VecDeque::new(),
            sum: WindowSum::new(),
            nan: 0,
        }
    }

    fn add(&mut self, axes: &Axes, row: &Value, prefix: bool) -> Result<()> {
        let point = Point::read(axes, row)?;
        self.nan += usize::from(point.nan());
        if let Some(previous) = self.points.back() {
            self.sum.change(&previous.area(&point)?, true);
        }
        // A growing prefix never needs to remove an earlier trapezoid.
        if prefix {
            self.points.clear();
        }
        self.points.push_back(point);
        Ok(())
    }

    fn remove(&mut self) -> Result<()> {
        let point = self
            .points
            .pop_front()
            .expect("frame contains the outgoing observation");
        self.nan -= usize::from(point.nan());
        if let Some(next) = self.points.front() {
            self.sum.change(&point.area(next)?, false);
        }
        Ok(())
    }

    fn value(&self, unit: Option<i64>) -> Result<Value> {
        if self.points.is_empty() {
            return Ok(Value::null());
        }
        if self.nan > 0 {
            return Value::from_bson(Bson::Double(f64::NAN));
        }
        let area = self.sum.value()?;
        Value::from_bson(match unit {
            Some(ms) => Binary::Divide.apply(&area, &Bson::Int64(ms), true)?,
            None => area,
        })
    }
}
