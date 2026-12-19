//! Relative document offsets within a sorted window partition.
use super::{lookup, Pending};
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
};
use bson::{Bson, Document, FieldName};
use std::collections::VecDeque;

pub(super) struct Shift {
    by: i32,
    pub(super) output: Expression,
    fallback: Value,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}

impl Shift {
    pub(super) fn parse(
        spec: &Document,
        operand: &Bson,
        sort: Option<&Document>,
        context: &Context,
    ) -> Result<Self> {
        let options = operand
            .as_document()
            .ok_or_else(|| invalid("Argument to $shift must be an object"))?;
        let mut by = None;
        let mut output = None;
        let mut fallback = Value::null();
        for (key, value) in options {
            match key.as_str() {
                Some("by") => {
                    by = crate::key::numeric_integer(value)?.and_then(|n| i32::try_from(n).ok());
                    if by.is_none() {
                        let mut message =
                            b"'$shift:by' field must be an integer, but found  by: ".to_vec();
                        crate::bson_diagnostic::value(&mut message, value)?;
                        return Err(Error::from_bytes(9, "FailedToParse", message));
                    }
                }
                Some("output") => output = Some(Expression::parse(value, context)?),
                Some("default") => {
                    let expr = Expression::parse(value, context)?.optimize()?;
                    if !expr.is_constant() {
                        return Err(invalid(
                            "'$shift:default' expression must yield a constant value.",
                        ));
                    }
                    fallback = expr
                        .evaluate(&Value::object(Vec::new()), None)?
                        .unwrap_or_else(Value::null);
                }
                _ => return Err(invalid("Unknown argument in $shift")),
            }
        }
        let output = output.ok_or_else(|| invalid("$shift requires an 'output' expression."))?;
        let by = by.ok_or_else(|| invalid("$shift requires 'by' as an integer value."))?;
        if let Some(field) = spec.keys().find(|key| *key != "$shift") {
            return Err(invalid(if field == "window" {
                "$shift does not accept a 'window' field".into()
            } else if field.starts_with('$') {
                "Cannot specify multiple functions in window function spec".into()
            } else {
                format!("Window function found an unknown argument: {field}")
            }));
        }
        if sort.is_none_or(Document::is_empty) {
            return Err(invalid("'$shift' requires a sortBy"));
        }
        Ok(Self {
            by,
            output,
            fallback,
        })
    }

    fn evaluate(&self, row: &Value) -> Result<Value> {
        Ok(self
            .output
            .evaluate(row, None)?
            .filter(|value| !value.is_missing())
            .unwrap_or_else(|| self.fallback.clone()))
    }

    pub(super) fn lag(&self) -> usize {
        self.by.min(0).unsigned_abs() as usize
    }

    pub(super) fn apply(
        &self,
        row: &Value,
        history: &History,
        pending: &mut VecDeque<Pending>,
        path: &[FieldName],
        bytes: &mut usize,
    ) -> Result<Option<Value>> {
        if self.by == 0 {
            return self.evaluate(row).map(Some);
        }
        if self.by < 0 {
            return match history.rows.len().checked_sub(self.lag()) {
                Some(index) => self.evaluate(&history.rows[index]).map(Some),
                None => Ok(Some(self.fallback.clone())),
            };
        }
        // Only resolve a forward reference after its source arrives. The
        // queue may still contain completed rows from the previous partition.
        let distance = self.by as usize;
        if history.seen >= distance {
            let index = pending.len() - distance;
            let waiting = &mut pending[index];
            let value = self.evaluate(row)?;
            let extra = value.memory();
            *bytes = bytes.saturating_add(extra);
            waiting.bytes = waiting.bytes.saturating_add(extra);
            let result = lookup::write(&waiting.row, path, value);
            waiting.row = result.with_rand_val(waiting.row.rand_val());
            waiting.waits -= 1;
        }
        Ok(None)
    }

    pub(super) fn fallback(&self) -> Value {
        self.fallback.clone()
    }
}

/// Every lag reads original documents. Multiple output fields share one
/// bounded history, including when they overwrite each other's input paths.
pub(super) struct History {
    capacity: usize,
    rows: VecDeque<Value>,
    seen: usize,
    pub(super) bytes: usize,
}

impl History {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            rows: VecDeque::new(),
            seen: 0,
            bytes: 0,
        }
    }

    pub(super) fn push(&mut self, row: Value) {
        self.seen += 1;
        if self.capacity == 0 {
            return;
        }
        if self.rows.len() == self.capacity {
            let released = self.rows.pop_front().unwrap();
            self.bytes -= released.memory();
        }
        self.bytes = self.bytes.saturating_add(row.memory());
        self.rows.push_back(row);
    }

    pub(super) fn clear(&mut self) {
        self.seen = 0;
        self.rows.clear();
        self.bytes = 0;
    }
}
