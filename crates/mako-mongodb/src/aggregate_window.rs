//! Partition sorting, ranking, carry-forward and interpolation for $setWindowFields and $fill.
use super::{lookup, sorting::Sorting, Stage};
use crate::{
    arithmetic::{Arithmetic, Binary},
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    expression::{compare_values, field_path, Context, Dependencies, Expression},
    expression_value::Value,
    session_cache::check_interrupt,
};
use bson::{Bson, Document, FieldName};
use std::{cmp::Ordering, collections::VecDeque};

#[path = "aggregate_window_shift.rs"]
mod shift;

#[path = "aggregate_window_average.rs"]
mod average;

pub(super) struct Column {
    path: Vec<FieldName>,
    input: Function,
    last: Option<Value>,
    position: Option<Bson>,
    gap: usize,
}

struct Pending {
    row: Value,
    position: Bson,
    waits: usize,
    bytes: usize,
}

pub(super) struct Window {
    range_columns: Vec<usize>,
    range_keys: Vec<Bson>,
    pending_error: Option<Error>,
    history: shift::History,
    ranks: Option<Ranks>,
    partition: Option<Expression>,
    keys: Option<Sorting>,
    sorted: Option<Sorting>,
    columns: Vec<Column>,
    position: Option<Expression>,
    active: Option<Value>,
    previous: Option<Bson>,
    pending: VecDeque<Pending>,
    bytes: usize,
    draining: bool,
}

#[derive(Clone, Copy)]
enum Rank {
    Document,
    Standard,
    Dense,
}

#[derive(Default)]
struct Ranks {
    key: Option<Value>,
    number: i64,
    rank: i64,
    dense: i64,
}

impl Ranks {
    fn advance(&mut self, key: &Value) -> Result<()> {
        self.number += 1;
        let same = match &self.key {
            None => false,
            Some(last) if last.is_nullish() && key.is_nullish() => true,
            Some(last) => compare_values(last, key)? == Ordering::Equal,
        };
        if !same {
            self.rank = self.number;
            self.dense += 1;
            self.key = Some(key.clone());
        }
        Ok(())
    }

    fn value(&self, kind: Rank) -> Result<Value> {
        let n = match kind {
            Rank::Document => self.number,
            Rank::Standard => self.rank,
            Rank::Dense => self.dense,
        };
        Value::from_bson(i32::try_from(n).map_or(Bson::Int64(n), Bson::Int32))
    }
}

enum Function {
    MovingAverage(Box<average::Average>),
    Shift(Box<shift::Shift>),
    Accumulator(Box<super::grouping::frame::Frame>),
    Rank(Rank),
    Locf(Box<Expression>),
    Linear(Box<Expression>),
}

impl Column {
    pub(super) fn fill(path: Vec<FieldName>, input: Expression, linear: bool) -> Self {
        let input = if linear {
            Function::Linear(Box::new(input))
        } else {
            Function::Locf(Box::new(input))
        };
        Self::new(path, input)
    }

    fn new(path: Vec<FieldName>, input: Function) -> Self {
        Self {
            path,
            input,
            last: None,
            position: None,
            gap: 0,
        }
    }

    fn linear(&self) -> bool {
        matches!(self.input, Function::Linear(_))
    }

    fn expression(&mut self) -> Option<&mut Expression> {
        match &mut self.input {
            Function::MovingAverage(average) => Some(&mut average.input),
            Function::Shift(shift) => Some(&mut shift.output),
            Function::Accumulator(frame) => Some(frame.expression()),
            Function::Rank(_) => None,
            Function::Locf(expr) | Function::Linear(expr) => Some(expr),
        }
    }

    fn parse(
        name: &FieldName,
        value: &Bson,
        sort: Option<&Document>,
        context: &Context,
    ) -> Result<Self> {
        let spec = value.as_document().ok_or_else(|| {
            Error::new(
                9,
                "FailedToParse",
                format!("The field '{name}' must be an object"),
            )
        })?;
        let (key, operand) = spec
            .iter()
            .find(|(key, _)| key.as_bytes().starts_with(b"$"))
            .ok_or_else(|| {
                let mut message = "Expected a $-prefixed window function".to_string();
                if let Some(key) = spec.keys().next() {
                    message.push_str(&format!(", {key}"));
                }
                Error::new(9, "FailedToParse", message)
            })?;
        let input = match key.as_str() {
            Some("$expMovingAvg") => Function::MovingAverage(Box::new(average::Average::parse(
                spec, operand, sort, context,
            )?)),
            Some("$shift") => {
                Function::Shift(Box::new(shift::Shift::parse(spec, operand, sort, context)?))
            }
            Some(op @ ("$rank" | "$denseRank" | "$documentNumber")) => {
                if spec.len() != 1 {
                    return Err(Error::new(
                        5371601,
                        "Location5371601",
                        "Rank style window functions take no other arguments",
                    ));
                }
                if sort.is_none_or(|by| by.len() != 1) {
                    return Err(Error::new(5371602,"Location5371602", format!("{op} must be specified with a top level sortBy expression with exactly one element")));
                }
                if !operand.as_document().is_some_and(Document::is_empty) {
                    return Err(Error::new(
                        5371603,
                        "Location5371603",
                        format!("{op} must be specified with '{{}}' as the value"),
                    ));
                }
                Function::Rank(match op {
                    "$rank" => Rank::Standard,
                    "$denseRank" => Rank::Dense,
                    _ => Rank::Document,
                })
            }
            Some(op @ ("$locf" | "$linearFill")) => {
                if let Some(field) = spec.keys().find(|other| *other != key) {
                    let message = if field == "window" {
                        format!("'window' field is not allowed in {op}")
                    } else if field.as_bytes().starts_with(b"$") {
                        "Cannot specify two functions in window function spec".into()
                    } else {
                        format!("Window function found an unknown argument: {field}")
                    };
                    return Err(Error::new(9, "FailedToParse", message));
                }
                let expr = Box::new(Expression::parse(operand, context)?);
                if op == "$locf" {
                    Function::Locf(expr)
                } else {
                    Function::Linear(expr)
                }
            }
            Some(
                "$sum" | "$avg" | "$count" | "$stdDevPop" | "$stdDevSamp" | "$min" | "$max"
                | "$first" | "$last" | "$push" | "$firstN" | "$lastN" | "$minN" | "$maxN"
                | "$addToSet" | "$percentile" | "$median" | "$covariancePop" | "$covarianceSamp"
                | "$integral" | "$derivative",
            ) => Function::Accumulator(Box::new(super::grouping::frame::Frame::parse(
                spec, key, operand, sort, context,
            )?)),
            Some("$bottom" | "$bottomN" | "$top" | "$topN") => {
                return Err(Error::unsupported(format!(
                    "window function {key} is not implemented"
                )))
            }
            _ => {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    format!("Unrecognized window function, {key}"),
                ))
            }
        };
        Ok(Self::new(field_path(name)?, input))
    }
}

pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Stage> {
    let spec = operand.as_document().ok_or_else(|| {
        Error::new(
            9,
            "FailedToParse",
            format!(
                "the $setWindowFields stage specification must be an object, found {}",
                bson_type_name(operand)
            ),
        )
    })?;
    let (mut partition, mut sort, mut output) = (None, None, None);
    for (key, value) in spec {
        match key.as_str() {
            Some("partitionBy") => partition = Some(Expression::parse(value, context)?),
            Some("sortBy" | "output") if matches!(value, Bson::Null | Bson::Undefined) => {}
            Some("sortBy") => {
                sort = Some(
                    value
                        .as_document()
                        .ok_or_else(|| wrong_type("$setWindowFields.sortBy", value, "object"))?,
                )
            }
            Some("output") => {
                output = Some(
                    value
                        .as_document()
                        .ok_or_else(|| wrong_type("$setWindowFields.output", value, "object"))?,
                )
            }
            _ => return Err(unknown("$setWindowFields", key)),
        }
    }
    let output = output.ok_or_else(|| missing("$setWindowFields.output"))?;
    let mut columns = Vec::with_capacity(output.len());
    for (name, value) in output {
        columns.push(Column::parse(name, value, sort, context)?);
    }
    build(partition, sort, columns, allow_disk)
}
pub(super) fn build(
    partition: Option<Expression>,
    sort: Option<&Document>,
    columns: Vec<Column>,
    allow_disk: bool,
) -> Result<Stage> {
    let ranks = columns
        .iter()
        .any(|c| matches!(c.input, Function::Rank(_)))
        .then(Ranks::default);
    let linear = columns.iter().any(Column::linear);
    let by = sort.filter(|spec| !spec.is_empty());
    if linear && by.is_none_or(|spec| spec.len() != 1) {
        return Err(Error::new(605001,"Location605001","$linearFill must be specified with a top level sortBy expression with exactly one element"));
    }
    let keys = by.map(Sorting::accumulator_pattern).transpose()?;
    // Sort on evaluated keys. Private names describe the sort directions
    // only and never become fields on a user document.
    let mut pattern = Document::new();
    if partition.is_some() {
        pattern.insert("partition", 1);
    }
    if let Some(keys) = &keys {
        keys.validate()?;
        for (i, asc) in keys.directions().enumerate() {
            pattern.insert(format!("k{i}"), if asc { 1 } else { -1 });
        }
    }
    let sorted = if pattern.is_empty() {
        None
    } else {
        Some(Sorting::parse(&Bson::Document(pattern), allow_disk)?)
    };
    let position = if linear {
        let name = by.unwrap().keys().next().unwrap();
        Some(Expression::field(field_path(name)?))
    } else {
        None
    };
    let lag = columns
        .iter()
        .filter_map(|column| match &column.input {
            Function::Shift(shift) => Some(shift.lag()),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    Ok(Stage::Window(Box::new(Window {
        range_columns: columns
            .iter()
            .enumerate()
            .filter_map(|(i, column)| match &column.input {
                Function::Accumulator(frame) if frame.has_range() => Some(i),
                _ => None,
            })
            .collect(),
        range_keys: Vec::new(),
        pending_error: None,
        history: shift::History::new(lag),
        ranks,
        partition,
        keys,
        sorted,
        columns,
        position,
        active: None,
        previous: None,
        pending: VecDeque::new(),
        bytes: 0,
        draining: false,
    })))
}
pub(super) fn kind(value: &Value) -> &'static str {
    if let Some(scalar) = value.scalar() {
        bson_type_name(scalar)
    } else if value.fields().is_some() {
        "object"
    } else if value.is_missing() {
        "missing"
    } else {
        "array"
    }
}

pub(super) fn numeric(value: &Bson) -> bool {
    matches!(
        value,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    )
}

impl Column {
    fn interpolate(
        &mut self,
        end: &Bson,
        value: &Value,
        pending: &mut VecDeque<Pending>,
    ) -> Result<()> {
        let Some(y) = value.scalar().filter(|v| numeric(v)) else {
            let message = if self.gap != 0 {
                format!(
                    "can't $subtract {} from {}",
                    kind(self.last.as_ref().unwrap()),
                    kind(value)
                )
            } else {
                format!(
                    "Value to be filled must be numeric or nullish, but found {}",
                    kind(value)
                )
            };
            return Err(Error::new(14, "TypeMismatch", message));
        };
        if self.gap != 0 {
            let start = self.position.as_ref().unwrap();
            let base = self.last.as_ref().unwrap().scalar().unwrap();
            let dy = Binary::Subtract.apply(y, base, true)?;
            let dx = Binary::Subtract.apply(end, start, true)?;
            let slope = Binary::Divide.apply(&dy, &dx, true)?;
            for waiting in pending.iter_mut().rev().take(self.gap) {
                check_interrupt()?;
                let delta = Binary::Subtract.apply(&waiting.position, start, true)?;
                let offset = Arithmetic::Multiply.apply(&slope, Some(&delta))?.0;
                let result = Arithmetic::Add.apply(&offset, Some(base))?.0;
                let filled = lookup::write(&waiting.row, &self.path, Value::from_bson(result)?);
                waiting.row = filled.with_rand_val(waiting.row.rand_val());
                waiting.waits -= 1;
            }
            self.gap = 0;
        }
        self.position = Some(end.clone());
        Ok(())
    }
}

impl Window {
    pub fn dependencies(&mut self, deps: &mut Dependencies) {
        deps.whole = true;
        if let Some(partition) = &mut self.partition {
            partition.dependencies(deps);
        }
        for column in &mut self.columns {
            if let Some(expr) = column.expression() {
                expr.dependencies(deps);
            }
        }
        if let Some(keys) = &self.keys {
            keys.dependencies(deps);
        }
    }

    pub fn optimize(&mut self) -> Result<()> {
        if let Some(partition) = self.partition.take() {
            self.partition = Some(partition.optimize()?);
        }
        for column in &mut self.columns {
            if let Some(expr) = column.expression() {
                *expr = std::mem::replace(expr, Expression::Remove).optimize()?;
            }
        }
        Ok(())
    }

    pub fn push(&mut self, row: Value) -> Result<Option<Value>> {
        let Some(sort) = &mut self.sorted else {
            self.accept(row, Bson::Null)?;
            return Ok(self.pop_ready());
        };
        let mut key = Vec::new();
        if let Some(partition) = &self.partition {
            let value = partition.evaluate(&row, None)?.unwrap_or_else(Value::null);
            if kind(&value) == "array" {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "An expression used to partition cannot evaluate to value of type array",
                ));
            }
            key.push(value);
        }
        if let Some(by) = &self.keys {
            key.extend(by.key(&row)?);
        }
        sort.push_keyed(row, key)?;
        Ok(None)
    }

    pub fn finish(&mut self) -> Result<()> {
        if let Some(sort) = &mut self.sorted {
            sort.finish()?;
            self.draining = true;
        } else {
            self.end_partition()?;
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        if let Some(sort) = &mut self.sorted {
            sort.clear();
        }
        self.draining = false;
        self.pending.clear();
        self.range_keys = Vec::new();
        self.pending_error = None;
        self.range_columns.clear();
        self.history.clear();
        self.bytes = 0;
        self.columns.clear();
        self.active = None;
        self.previous = None;
        self.ranks = None;
    }

    fn end_partition(&mut self) -> Result<()> {
        self.history.clear();
        // An open gap at the end of a partition retains the null placeholders.
        for waiting in &mut self.pending {
            waiting.waits = 0;
        }
        let mut failure = None;
        for column in &mut self.columns {
            if let Function::MovingAverage(average) = &mut column.input {
                average.state.reset();
            }
            if let Function::Accumulator(frame) = &mut column.input {
                if let Some((index, error)) = frame.finish(
                    self.pending.len(),
                    &self.range_keys,
                    |index, result, extra| {
                        let waiting = &mut self.pending[index];
                        self.bytes = self.bytes.saturating_add(extra);
                        waiting.bytes = waiting.bytes.saturating_add(extra);
                        check_buffer(self.bytes)?;
                        let output = lookup::write(&waiting.row, &column.path, result);
                        waiting.row = output.with_rand_val(waiting.row.rand_val());
                        Ok(())
                    },
                )? {
                    if failure.as_ref().is_none_or(|(at, _)| index < *at) {
                        failure = Some((index, error));
                    }
                }
            }
            column.last = None;
            column.position = None;
            column.gap = 0;
        }
        // Yield completed batches before reporting the first invalid
        // output row, including when several functions share a partition.
        if let Some((index, error)) = failure {
            self.pending.truncate(index);
            self.pending_error = Some(error);
            self.draining = false;
        }
        self.range_keys = Vec::new();
        self.previous = None;
        self.active = None;
        if let Some(ranks) = &mut self.ranks {
            *ranks = Ranks::default();
        }
        Ok(())
    }

    fn pop_ready(&mut self) -> Option<Value> {
        if self.pending.front()?.waits != 0 {
            return None;
        }
        let waiting = self.pending.pop_front().unwrap();
        self.bytes -= waiting.bytes;
        Some(waiting.row)
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        loop {
            check_interrupt()?;
            if let Some(row) = self.pop_ready() {
                return Ok(Some(row));
            }
            if let Some(error) = self.pending_error.take() {
                return Err(error);
            }
            if !self.draining {
                return Ok(None);
            }
            let Some((key, row)) = self.sorted.as_mut().unwrap().next_keyed()? else {
                self.end_partition()?;
                self.draining = false;
                continue;
            };
            if self.partition.is_some() {
                if let Some(active) = &self.active {
                    if compare_values(active, &key[0])? != Ordering::Equal {
                        self.end_partition()?;
                        if self.pending_error.is_some() {
                            continue;
                        }
                    }
                }
                self.active = Some(key[0].clone());
            }
            if let Some(ranks) = &mut self.ranks {
                ranks.advance(key.last().expect("validated rank sort"))?;
            }
            let position = if let Some(expression) = &self.position {
                // Key extraction can turn an array into its minimum or maximum.
                // Interpolation checks the original field, including missing.
                let x = expression
                    .evaluate(&row, None)?
                    .unwrap_or_else(Value::missing);
                let Some(scalar) = x
                    .scalar()
                    .filter(|v| numeric(v) || matches!(v, Bson::DateTime(_)))
                else {
                    return Err(Error::new(
                        14,
                        "TypeMismatch",
                        format!(
                            "Value of the sortBy field must be numeric or a date, but found {}",
                            kind(&x)
                        ),
                    ));
                };
                if let Some(previous) = &self.previous {
                    if crate::compare::compare(previous, scalar)? == Ordering::Equal {
                        return Err(Error::new(6050106,"Location6050106","There can be no repeated values in the sort field in the same partition"));
                    }
                    if matches!(previous, Bson::DateTime(_)) != matches!(scalar, Bson::DateTime(_))
                    {
                        return Err(Error::new(
                            14,
                            "TypeMismatch",
                            format!("Conflicting sort value types, previously received type {}, but found {}",bson_type_name(previous),bson_type_name(scalar)),
                        ));
                    }
                }
                self.previous = Some(scalar.clone());
                scalar.clone()
            } else {
                Bson::Null
            };
            self.accept(row, position)?;
        }
    }

    fn accept(&mut self, row: Value, position: Bson) -> Result<()> {
        let mut output = row.clone();
        let mut waits = 0;
        let mut input_bytes = 0usize;
        // All range outputs use the same sort key. Validate before mutating
        // any accumulator so a bad key can end the preceding valid prefix.
        if !self.range_columns.is_empty() {
            let mut key = Bson::Null;
            for &index in &self.range_columns {
                let Function::Accumulator(frame) = &self.columns[index].input else {
                    unreachable!()
                };
                match frame.range_key(&row) {
                    Ok(value) => key = value,
                    Err(error) => {
                        if !self.range_keys.is_empty() {
                            self.end_partition()?;
                        }
                        // Batches filled by earlier rows must be delivered
                        // before a later getMore reports the bad sort value.
                        self.pending_error.get_or_insert(error);
                        self.draining = false;
                        return Ok(());
                    }
                }
            }
            self.range_keys.push(key);
            input_bytes = std::mem::size_of::<Bson>();
        }
        for column in &mut self.columns {
            let value = match &mut column.input {
                Function::MovingAverage(average) => {
                    output = lookup::write(&output, &column.path, average.push(&row)?);
                    continue;
                }
                Function::Shift(shift) => {
                    let result = shift.apply(
                        &row,
                        &self.history,
                        &mut self.pending,
                        &column.path,
                        &mut self.bytes,
                    )?;
                    let value = result.unwrap_or_else(|| {
                        waits += 1;
                        shift.fallback()
                    });
                    output = lookup::write(&output, &column.path, value);
                    continue;
                }
                Function::Accumulator(frame) => {
                    let (value, bytes) = frame.push(&row)?;
                    input_bytes = input_bytes.saturating_add(bytes);
                    if value.is_none() {
                        waits += 1;
                    }
                    output =
                        lookup::write(&output, &column.path, value.unwrap_or_else(Value::null));
                    continue;
                }
                Function::Rank(rank) => {
                    let n = self.ranks.as_ref().unwrap().value(*rank)?;
                    output = lookup::write(&output, &column.path, n);
                    continue;
                }
                Function::Locf(expr) | Function::Linear(expr) => {
                    expr.evaluate(&row, None)?.unwrap_or_else(Value::null)
                }
            };
            let filled = if !value.is_nullish() {
                if column.linear() {
                    column.interpolate(&position, &value, &mut self.pending)?;
                }
                column.last = Some(value.clone());
                value
            } else if column.linear() {
                if column.last.is_some() {
                    column.gap += 1;
                    waits += 1;
                }
                Value::null()
            } else {
                column.last.clone().unwrap_or_else(Value::null)
            };
            output = lookup::write(&output, &column.path, filled);
        }
        let bytes = output
            .memory()
            .saturating_add(input_bytes)
            .saturating_add(std::mem::size_of::<Pending>());
        self.bytes = self.bytes.saturating_add(bytes);
        self.history.push(row.clone());
        check_buffer(self.bytes.saturating_add(self.history.bytes))?;
        self.pending.push_back(Pending {
            row: output.with_rand_val(row.rand_val()),
            position,
            waits,
            bytes,
        });
        Ok(())
    }
}

fn check_buffer(bytes: usize) -> Result<()> {
    if bytes > 100 * 1024 * 1024 {
        return Err(Error::new(
            292,
            "QueryExceededMemoryLimitNoDiskUseAllowed",
            "Window buffer exceeded 100 MiB",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn fill_spilled_partitions_keep_independent_linear_gaps() {
        let spec = Bson::Document(doc! {
            "partitionBy": "$group",
            "sortBy": {"time": 1},
            "output": {"a": {"method":"linear"}, "b": {"method":"linear"}, "c":{"method":"locf"}}
        });
        let mut stages = super::super::fill::parse(&spec, &Context::default(), true).unwrap();
        let Stage::Window(stage) = &mut stages[0] else {
            unreachable!()
        };
        stage.sorted.as_mut().unwrap().use_shared_spill(256);
        for time in (0..6).rev() {
            for group in [1, 0] {
                let mut row = doc! {"group":group,"time":time};
                if time == 0 || time == 4 {
                    row.insert("a", time + 10 * group);
                }
                if time == 1 || time == 5 {
                    row.insert("b", time * 2);
                    row.insert("c", group);
                }
                assert!(stage
                    .push(Value::from_document(row).unwrap())
                    .unwrap()
                    .is_none());
            }
        }
        stage.finish().unwrap();
        for group in 0..2 {
            for time in 0..6 {
                let row = stage.next().unwrap().unwrap().materialize(2048).unwrap();
                let row = row.as_document().unwrap();
                assert_eq!(
                    (row.get_i32("group"), row.get_i32("time")),
                    (Ok(group), Ok(time))
                );
                let a = time + 10 * group;
                let expected_a = match time {
                    0 | 4 => Bson::Int32(a),
                    5 => Bson::Null,
                    _ => Bson::Double(a as f64),
                };
                let expected_b = match time {
                    1 | 5 => Bson::Int32(time * 2),
                    0 => Bson::Null,
                    _ => Bson::Double((time * 2) as f64),
                };
                assert_eq!(row.get("a"), Some(&expected_a));
                assert_eq!(row.get("b"), Some(&expected_b));
                let c = if time == 0 {
                    Bson::Null
                } else {
                    Bson::Int32(group)
                };
                assert_eq!(row.get("c"), Some(&c));
            }
        }
        assert!(stage.next().unwrap().is_none());
        assert_eq!(stage.bytes, 0);
    }
}
