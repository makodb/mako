//! Partition sorting, ranking, carry-forward and interpolation for $setWindowFields and $fill.
use super::{lookup, sorting::Sorting, Stage};
use crate::{
    arithmetic::{Arithmetic, Binary},
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type},
    error::{Error, Result},
    expression::{compare_values, field_path, Context, Dependencies, Expression},
    expression_value::Value,
    pipeline_stage::Transform,
    projection::Projection,
    session_cache::check_interrupt,
};
use bson::{Bson, Document, FieldName, FieldPath};
use std::{cmp::Ordering, collections::VecDeque};

#[path = "aggregate_window_shift.rs"]
mod shift;

#[path = "aggregate_window_average.rs"]
mod average;

#[path = "aggregate_window_explain.rs"]
mod explain;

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
    buffered: Option<Value>,
    closed: bool,
    columns: Vec<Column>,
    position: Option<Expression>,
    active: Option<Value>,
    previous: Option<Bson>,
    pending: VecDeque<Pending>,
    bytes: usize,
    metrics: Option<Box<explain::Metrics>>,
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
                | "$integral" | "$derivative" | "$top" | "$topN" | "$bottom" | "$bottomN",
            ) => Function::Accumulator(Box::new(super::grouping::frame::Frame::parse(
                spec, key, operand, sort, context,
            )?)),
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

pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Vec<Stage>> {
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
) -> Result<Vec<Stage>> {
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
    // Share ordinary sort planning, including a matching index, disk spill,
    // and sort elimination. A computed partition expression is evaluated once
    // per row and its temporary field is removed after the window.
    const TEMP: &str = "__internal_setWindowFields_partition_key";
    let mut stages = Vec::new();
    let mut pattern = Document::new();
    let mut computed = false;
    let partition = match partition.map(Expression::optimize).transpose()? {
        None | Some(Expression::Constant(_)) => None,
        Some(Expression::Field(path)) => {
            if path.parts.is_empty() {
                return Err(Error::new(
                    16409,
                    "Location16409",
                    "FieldPath::tail() called on single element path",
                ));
            }
            pattern.insert(path.parts.join_names("."), 1);
            Some(Expression::Field(path))
        }
        Some(expression) => {
            computed = true;
            let projection = Projection::assignment(TEMP, expression)?;
            stages.push(Stage::Transform(Box::new(Transform::Project(projection))));
            pattern.insert(TEMP, 1);
            Some(Expression::field(vec![TEMP.into()]))
        }
    };
    if let Some(keys) = &keys {
        keys.validate()?;
        for (path, value) in keys.diagnostic_pattern() {
            if !pattern.contains_key(&path) {
                pattern.insert(path, value);
            }
        }
    }
    if !pattern.is_empty() {
        stages.push(Stage::Sort(Box::new(Sorting::parse(
            &Bson::Document(pattern),
            allow_disk,
        )?)));
    }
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
    stages.push(Stage::Window(Box::new(Window {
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
        buffered: None,
        closed: false,
        columns,
        position,
        active: None,
        previous: None,
        pending: VecDeque::new(),
        bytes: 0,
        metrics: None,
    })));
    if computed {
        let drop = Projection::parse_unset(&[TEMP])?;
        stages.push(Stage::Transform(Box::new(Transform::Project(drop))));
    }
    Ok(stages)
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
                waiting.row = filled.with_metadata(&waiting.row);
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
        // The pipeline's dependency pass retains the whole row unless
        // a later projection, group or count limits what escapes.
        if let Some(partition) = &mut self.partition {
            partition.dependencies(deps);
        }
        for column in &mut self.columns {
            if let Function::Accumulator(frame) = &mut column.input {
                frame.dependencies(deps);
            } else if let Some(expr) = column.expression() {
                expr.dependencies(deps);
            }
        }
        if let Some(keys) = &self.keys {
            keys.dependencies(deps);
        }
    }

    pub fn optimize(&mut self) -> Result<()> {
        for column in &mut self.columns {
            if let Some(expr) = column.expression() {
                *expr = std::mem::replace(expr, Expression::Remove).optimize()?;
            }
        }
        Ok(())
    }

    pub(super) fn assignments(&self) -> impl Iterator<Item = &FieldName> {
        self.columns
            .iter()
            .filter(|c| c.path.len() == 1)
            .map(|c| &c.path[0])
    }

    pub(super) fn preserves(&self, sort: &Sorting) -> bool {
        sort.paths().all(|key| {
            self.columns
                .iter()
                .all(|c| !key.starts_with(&c.path) && !c.path.starts_with(key))
        })
    }

    pub fn push(&mut self, row: Value) -> Result<Option<Value>> {
        check_interrupt()?;
        // Advancing the input cursor can read a row without evaluating its
        // functions. Defer that work until the consumer asks for the row.
        if !self.closed
            && self.pending.len() == 1
            && self.pending[0].waits == 0
            && self.frames_ready(1)?
        {
            self.buffered = Some(row);
            return self.next();
        }
        if let Some(partition) = &self.partition {
            let value = partition.evaluate(&row, None)?.unwrap_or_else(Value::null);
            if kind(&value) == "array" {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "An expression used to partition cannot evaluate to value of type array",
                ));
            }
            if let Some(active) = &self.active {
                if compare_values(active, &value)? != Ordering::Equal {
                    self.end_partition()?;
                    // Drain completed frames before evaluating the next row.
                    // Its expressions may fail on a later getMore.
                    if !self.pending.is_empty() || self.pending_error.is_some() {
                        self.buffered = Some(row);
                        return self.next();
                    }
                }
            }
            self.active = Some(value);
        }
        self.closed = false;
        if let Some(ranks) = &mut self.ranks {
            let keys = self.keys.as_ref().expect("rank sort").key(&row)?;
            ranks.advance(&keys[0])?;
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
                    return Err(Error::new(
                        6050106,
                        "Location6050106",
                        "There can be no repeated values in the sort field in the same partition",
                    ));
                }
                if matches!(previous, Bson::DateTime(_)) != matches!(scalar, Bson::DateTime(_)) {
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
        self.next()
    }

    pub fn finish(&mut self) -> Result<()> {
        self.end_partition()
    }

    pub fn clear(&mut self) {
        self.buffered = None;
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
        self.closed = true;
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
                        waiting.row = output.with_metadata(&waiting.row);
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
        }
        self.range_keys = Vec::new();
        self.previous = None;
        self.active = None;
        self.track_memory();
        if let Some(ranks) = &mut self.ranks {
            *ranks = Ranks::default();
        }
        Ok(())
    }

    fn retained_bytes(&self) -> usize {
        let keys = std::mem::size_of_val(self.range_keys.as_slice());
        let buffer = self
            .bytes
            .saturating_add(keys)
            .saturating_add(self.history.bytes);
        self.columns
            .iter()
            .fold(buffer, |total, column| match &column.input {
                Function::Accumulator(frame) => total.saturating_add(frame.retained()),
                _ => total,
            })
    }

    fn frames_ready(&self, pending: usize) -> Result<bool> {
        for column in &self.columns {
            if let Function::Accumulator(frame) = &column.input {
                if !frame.ready(pending, &self.range_keys)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        if self.pending.front().is_none_or(|row| row.waits != 0) {
            if let Some(error) = self.pending_error.take() {
                return Err(error);
            }
            if let Some(row) = self.buffered.take() {
                return self.push(row);
            }
            return Ok(None);
        }
        let pending = self.pending.len();
        if !self.closed {
            // The reference advances its partition iterator before
            // returning a row. Do not evaluate a partial frame while
            // another column still requires more input.
            if (pending < 2 && self.buffered.is_none()) || !self.frames_ready(pending)? {
                return Ok(None);
            }
            let first = self.pending.front_mut().unwrap();
            for column in &mut self.columns {
                if let Function::Accumulator(frame) = &mut column.input {
                    if frame.delayed() {
                        let result = frame.evaluate(pending, &self.range_keys)?;
                        let output = lookup::write(&first.row, &column.path, result);
                        first.row = output.with_metadata(&first.row);
                    }
                }
            }
            self.track_memory();
        }
        let waiting = self.pending.pop_front().unwrap();
        self.bytes -= waiting.bytes;
        Ok(Some(waiting.row))
    }

    fn accept(&mut self, row: Value, position: Bson) -> Result<()> {
        let mut output = row.clone();
        let mut waits = 0;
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
                        return Ok(());
                    }
                }
            }
            self.range_keys.push(key);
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
                    let value = frame.push(&row)?;
                    if value.is_none() && !frame.delayed() {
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
            .saturating_add(std::mem::size_of::<Pending>());
        self.bytes = self.bytes.saturating_add(bytes);
        self.history.push(row.clone());
        self.track_memory();
        check_buffer(self.retained_bytes())?;
        self.pending.push_back(Pending {
            row: output.with_metadata(&row),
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
        let [Stage::Sort(sort), Stage::Window(stage)] = stages.as_mut_slice() else {
            unreachable!()
        };
        sort.use_shared_spill(256);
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
                sort.push(Value::from_document(row).unwrap()).unwrap();
            }
        }
        sort.finish().unwrap();
        let mut rows = VecDeque::new();
        while let Some(input) = sort.next().unwrap() {
            rows.extend(stage.push(input).unwrap());
            while let Some(output) = stage.next().unwrap() {
                rows.push_back(output);
            }
        }
        stage.finish().unwrap();
        while let Some(output) = stage.next().unwrap() {
            rows.push_back(output);
        }
        for group in 0..2 {
            for time in 0..6 {
                let row = rows.pop_front().unwrap().materialize(2048).unwrap();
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
        assert!(rows.is_empty());
        assert_eq!(stage.bytes, 0);
    }
}
