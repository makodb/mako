//! The window methods share a sort, then value expressions run as $addFields.
use super::{lookup, sorting::Sorting, Stage};
use crate::{
    arithmetic::{Arithmetic, Binary},
    command::bson_type_name,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    expression::{compare_values, field_path, Context, Dependencies, Expression},
    expression_value::Value,
    pipeline_stage::Transform,
    session_cache::check_interrupt,
};
use bson::{doc, Bson, Document, FieldName};
use std::{cmp::Ordering, collections::VecDeque};

struct Column {
    path: Vec<FieldName>,
    input: Expression,
    linear: bool,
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

pub(super) struct Fill {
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

#[derive(Default)]
struct Options<'a> {
    partition: Option<&'a Bson>,
    fields: Option<Vec<&'a str>>,
    sort: Option<&'a Document>,
    output: Option<&'a Document>,
}

impl<'a> Options<'a> {
    fn parse(operand: &'a Bson) -> Result<Self> {
        let spec = operand.as_document().ok_or_else(|| {
            Error::new(
                9,
                "FailedToParse",
                format!(
                    "The $fill stage specification must be an object, found {}",
                    bson_type_name(operand)
                ),
            )
        })?;
        let mut options = Self::default();
        for (key, value) in spec {
            match key.as_str() {
                Some("partitionBy") => {
                    if !matches!(value, Bson::Document(_) | Bson::String(_)) {
                        return Err(wrong_types("$fill.partitionBy", value, ""));
                    }
                    options.partition = Some(value);
                }
                Some("sortBy" | "partitionByFields" | "output")
                    if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("sortBy") => {
                    options.sort = Some(
                        value
                            .as_document()
                            .ok_or_else(|| wrong_type("$fill.sortBy", value, "object"))?,
                    )
                }
                Some("partitionByFields") => {
                    let array = value
                        .as_array()
                        .ok_or_else(|| wrong_type("$fill.partitionByFields", value, "array"))?;
                    let mut fields = Vec::new();
                    for (index, field) in array.iter().enumerate() {
                        if !matches!(field, Bson::Null | Bson::Undefined) {
                            fields.push(field.as_str().ok_or_else(|| {
                                wrong_type(
                                    &format!("$fill.partitionByFields.{index}"),
                                    field,
                                    "string",
                                )
                            })?);
                        }
                    }
                    options.fields = Some(fields);
                }
                Some("output") => {
                    options.output = Some(
                        value
                            .as_document()
                            .ok_or_else(|| wrong_type("$fill.output", value, "object"))?,
                    )
                }
                _ => return Err(unknown("$fill", key)),
            }
        }
        Ok(options)
    }

    fn partition(&self, context: &Context, methods: bool) -> Result<Option<Expression>> {
        if self.partition.is_some() && self.fields.is_some() {
            return Err(Error::new(
                6050204,
                "Location6050204",
                "Maximum one of 'partitionBy' and 'partitionByFields can be specified in '$fill'",
            ));
        }
        if let Some(fields) = &self.fields {
            if fields.is_empty() {
                return Ok(None);
            }
            let mut compound = Document::new();
            for (index, path) in fields.iter().enumerate() {
                field_path(path)?;
                compound.insert(format!("k{index}"), format!("${path}"));
            }
            return Ok(Some(Expression::parse(&Bson::Document(compound), context)?));
        }
        if !methods {
            return Ok(None);
        }
        self.partition
            .map(|spec| Expression::parse(spec, context))
            .transpose()
    }
}

pub(super) fn parse(operand: &Bson, context: &Context, allow_disk: bool) -> Result<Vec<Stage>> {
    if context.api_strict() {
        return Err(Error::new(
            323,
            "APIStrictError",
            "$fill is not allowed with 'apiStrict: true' in API Version 1",
        ));
    }
    let options = Options::parse(operand)?;
    let output = options.output.ok_or_else(|| missing("$fill.output"))?;
    if output.is_empty() {
        return Err(Error::new(
            6050203,
            "Location6050203",
            "The output field in '$fill' must contain an object with at least one element",
        ));
    }
    let mut assignments = Document::new();
    let mut columns = Vec::new();
    for (field, spec) in output {
        let spec = spec.as_document().ok_or_else(|| {
            Error::new(
                6050200,
                "Location6050200",
                "Each fill output specification must be an object with exactly one field",
            )
        })?;
        let mut method = None;
        for (key, value) in spec {
            match key.as_str() {
                Some("value") => {}
                Some("method") if matches!(value, Bson::Null | Bson::Undefined) => {}
                Some("method") => {
                    method = Some(
                        value
                            .as_str()
                            .ok_or_else(|| wrong_type("$fill.method", value, "string"))?,
                    )
                }
                _ => return Err(unknown("$fill", key)),
            }
        }
        if let Some(value) = spec.get("value") {
            if method.is_some() {
                return Err(Error::new(6050201,"Location6050201","Each fill output specification must have exactly one of 'method' or 'value' fields, not both"));
            }
            assignments.insert(
                field.clone(),
                doc! {"$ifNull": [format!("${field}"),value.clone()]},
            );
        } else if let Some(method) = method {
            if !matches!(method, "locf" | "linear") {
                return Err(Error::new(
                    6050202,
                    "Location6050202",
                    "Method must be either locf or linear",
                ));
            }
            let input = Expression::parse(&Bson::String(format!("${field}")), context)?;
            columns.push(Column {
                input,
                path: field_path(field)?,
                linear: method == "linear",
                last: None,
                position: None,
                gap: 0,
            });
        }
    }
    let partition = options.partition(context, !columns.is_empty())?;
    let mut stages = Vec::new();
    if !columns.is_empty() {
        let linear = columns.iter().any(|c| c.linear);
        let by = options.sort.filter(|spec| !spec.is_empty());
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
        stages.push(Stage::Fill(Box::new(Fill {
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
        })));
    }
    if !assignments.is_empty() {
        let transform =
            Transform::parse(&"$addFields".into(), &Bson::Document(assignments), context)?.unwrap();
        stages.push(Stage::Transform(Box::new(transform)));
    }
    Ok(stages)
}

fn kind(value: &Value) -> &'static str {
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

fn numeric(value: &Bson) -> bool {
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

impl Fill {
    pub fn dependencies(&mut self, deps: &mut Dependencies) {
        deps.whole = true;
        if let Some(partition) = &mut self.partition {
            partition.dependencies(deps);
        }
        if let Some(keys) = &self.keys {
            keys.dependencies(deps);
        }
    }

    pub fn optimize(&mut self) -> Result<()> {
        if let Some(partition) = self.partition.take() {
            self.partition = Some(partition.optimize()?);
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
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        if let Some(sort) = &mut self.sorted {
            sort.clear();
        }
        self.draining = false;
        self.pending.clear();
        self.bytes = 0;
        self.end_partition();
    }

    fn end_partition(&mut self) {
        // An open gap at the end of a partition retains the null placeholders.
        for waiting in &mut self.pending {
            waiting.waits = 0;
        }
        for column in &mut self.columns {
            column.last = None;
            column.position = None;
            column.gap = 0;
        }
        self.previous = None;
        self.active = None;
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
            if !self.draining {
                return Ok(None);
            }
            let Some((key, row)) = self.sorted.as_mut().unwrap().next_keyed()? else {
                self.end_partition();
                self.draining = false;
                return Ok(self.pop_ready());
            };
            if self.partition.is_some() {
                if let Some(active) = &self.active {
                    if compare_values(active, &key[0])? != Ordering::Equal {
                        self.end_partition();
                    }
                }
                self.active = Some(key[0].clone());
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
        for column in &mut self.columns {
            let value = column
                .input
                .evaluate(&row, None)?
                .unwrap_or_else(Value::null);
            let filled = if !value.is_nullish() {
                if column.linear {
                    column.interpolate(&position, &value, &mut self.pending)?;
                }
                column.last = Some(value.clone());
                value
            } else if column.linear {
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
        if self.bytes > 100 * 1024 * 1024 {
            return Err(Error::new(
                292,
                "QueryExceededMemoryLimitNoDiskUseAllowed",
                "$fill interpolation buffer exceeded 100 MiB",
            ));
        }
        self.pending.push_back(Pending {
            row: output.with_rand_val(row.rand_val()),
            position,
            waits,
            bytes,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_spilled_partitions_keep_independent_linear_gaps() {
        let spec = Bson::Document(doc! {
            "partitionBy": "$group",
            "sortBy": {"time": 1},
            "output": {"a": {"method":"linear"}, "b": {"method":"linear"}, "c":{"method":"locf"}}
        });
        let mut stages = parse(&spec, &Context::default(), true).unwrap();
        let Stage::Fill(stage) = &mut stages[0] else {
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
