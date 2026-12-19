//! Document and range frames share $group's BSON arithmetic and selection rules.
//! Running totals and whole partitions use one accumulator. Other frames
//! retain evaluated inputs so an expression only runs once per document.
use super::accumulator::{Spec, State};
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    session_cache::check_interrupt,
};
use bson::{Bson, Document, FieldName};

#[path = "aggregate_window_deviation.rs"]
mod deviation;
use deviation::MovingDeviation;

#[path = "aggregate_window_range.rs"]
mod range;

#[path = "aggregate_window_ordered.rs"]
mod ordered;
use ordered::Ordered;

enum Bounds {
    Range(Box<range::Range>),
    All,
    Running,
    Current,
    Slice(Option<i64>, Option<i64>),
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}

fn offset(value: &Bson) -> Result<Option<i64>> {
    match value {
        Bson::String(s) if s == "unbounded" => Ok(None),
        Bson::String(s) if s == "current" => Ok(Some(0)),
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            crate::key::numeric_integer(value)?
                .map(Some)
                .ok_or_else(|| invalid("Numeric document-based bounds must be an integer"))
        }
        _ => Err(invalid(
            "Window bounds must be 'unbounded', 'current', or a number.",
        )),
    }
}

impl Bounds {
    fn parse(spec: &Document, sort: Option<&Document>, context: &Context) -> Result<Self> {
        let Some(window) = spec.get("window") else {
            return Ok(Self::All);
        };
        let window = window
            .as_document()
            .ok_or_else(|| invalid("'window' field must be an object"))?;
        if window.is_empty() {
            return Ok(Self::All);
        }
        if window.contains_key("range") {
            if window.contains_key("documents") {
                return Err(invalid(
                    "Window bounds can specify either 'documents' or 'unit', not both.",
                ));
            }
            return Ok(Self::Range(Box::new(range::Range::parse(
                window, sort, context,
            )?)));
        }
        if window.contains_key("unit") && window.contains_key("documents") {
            return Err(invalid(
                "Window bounds can only specify 'unit' with range-based bounds.",
            ));
        }
        let Some(documents) = window.get("documents").filter(|_| window.len() == 1) else {
            return Err(invalid("'window' field can only contain 'documents' as the only argument or 'range' with an optional 'unit' field"));
        };
        let Some(pair) = documents.as_array().filter(|pair| pair.len() == 2) else {
            let mut error = b"Window bounds must be a 2-element array: documents: ".to_vec();
            crate::bson_diagnostic::value(&mut error, documents)?;
            return Err(Error::from_bytes(9, "FailedToParse", error));
        };
        let lo = offset(&pair[0])?;
        let hi = offset(&pair[1])?;
        if let (Some(a), Some(b)) = (lo, hi) {
            if a > b {
                return Err(Error::new(
                    5339900,
                    "Location5339900",
                    format!("Lower bound must not exceed upper bound: [{a}, {b}]"),
                ));
            }
        }
        if lo.is_none() && hi.is_none() {
            return Ok(Self::All);
        }
        if sort.is_none() {
            return Err(Error::new(
                5339901,
                "Location5339901",
                "Document-based bounds require a sortBy",
            ));
        }
        Ok(match (lo, hi) {
            (None, Some(0)) => Self::Running,
            (Some(0), Some(0)) => Self::Current,
            _ => Self::Slice(lo, hi),
        })
    }
}

pub(in crate::aggregate) struct Frame {
    initialized: bool,
    spec: Spec,
    bounds: Bounds,
    deviation: Option<bool>,
    ordered: Option<Ordered>,
    state: Option<State>,
    inputs: Vec<Option<Value>>,
}

impl Frame {
    pub fn parse(
        spec: &Document,
        key: &FieldName,
        operand: &Bson,
        sort: Option<&Document>,
        context: &Context,
    ) -> Result<Self> {
        for field in spec.keys() {
            if field == key || field == "window" {
                continue;
            }
            if key == "$median" || key == "$percentile" {
                return Err(invalid(format!("{key} got unexpected argument: {field}")));
            }
            if field.starts_with('$') {
                return Err(invalid(
                    "Cannot specify two functions in window function spec",
                ));
            }
            return Err(invalid(format!(
                "Window function found an unknown argument: {field}"
            )));
        }
        if key == "$count" && !operand.as_document().is_some_and(Document::is_empty) {
            return Err(invalid("$count only accepts an empty object as input"));
        }
        let bounds = Bounds::parse(spec, sort, context)?;
        let mut operation = Document::new();
        operation.insert(key.clone(), operand.clone());
        let spec = Spec::window(&Bson::Document(operation), context)?;
        let moving = match &bounds {
            Bounds::Current | Bounds::Slice(Some(_), _) => true,
            Bounds::Range(range) => !range.prefix(),
            _ => false,
        };
        let ordered = match key.as_str() {
            Some("$addToSet") if moving => Some(Ordered::Set(Vec::new())),
            Some("$percentile" | "$median") if moving => Some(Ordered::quantiles(
                spec.probabilities.as_deref().unwrap(),
                key == "$median",
            )),
            _ => None,
        };
        Ok(Self {
            initialized: false,
            ordered,
            spec,
            bounds,
            deviation: match key.as_str() {
                Some("$stdDevPop") => Some(false),
                Some("$stdDevSamp") => Some(true),
                _ => None,
            },
            state: None,
            inputs: Vec::new(),
        })
    }

    pub fn expression(&mut self) -> &mut Expression {
        &mut self.spec.expression
    }

    // The window executor evaluates n against an empty document, once, even
    // on empty input. Defer errors until execution (including getMore).
    fn initialize(&mut self) -> Result<()> {
        if self.initialized {
            return Ok(());
        }
        if let Some(expr) = &mut self.spec.initializer {
            let value = expr.evaluate(&Value::object(Vec::new()), None)?;
            let n = crate::n_accumulator::validate(value.as_ref(), true, false)?;
            *expr = Expression::Constant(Value::from_bson(Bson::Int64(n as i64))?);
        }
        self.initialized = true;
        Ok(())
    }

    pub fn has_range(&self) -> bool {
        matches!(self.bounds, Bounds::Range(_))
    }

    pub fn range_key(&self, row: &Value) -> Result<Bson> {
        let Bounds::Range(range) = &self.bounds else {
            unreachable!()
        };
        range.read_key(row)
    }

    pub fn push(&mut self, row: &Value) -> Result<(Option<Value>, usize)> {
        self.initialize()?;
        if let (Bounds::Current, Some(values)) = (&self.bounds, &mut self.ordered) {
            let input = self.spec.expression.evaluate(row, None)?;
            values.clear();
            return Ok((Some(values.update(&[], &[input], false)?), 0));
        }
        if let (Bounds::Current, Some(sample)) = (&self.bounds, self.deviation) {
            let input = self.spec.expression.evaluate(row, None)?;
            let result = MovingDeviation::new().advance(&[input], 0, 1, sample, false);
            return Ok((Some(Value::from_bson(result)?), 0));
        }
        if matches!(self.bounds, Bounds::Slice(..) | Bounds::Range(_)) {
            let input = self.spec.expression.evaluate(row, None)?;
            let bytes = std::mem::size_of::<Option<Value>>()
                .saturating_add(self.ordered.as_ref().map_or(0, Ordered::entry_size))
                .saturating_add(input.as_ref().map_or(0, Value::memory));
            self.inputs.push(input);
            return Ok((None, bytes));
        }
        if self.state.is_none() {
            self.state = Some(State::new(&self.spec, &Value::null(), false)?);
        }
        let state = self.state.as_mut().unwrap();
        state.add_row(row, &self.spec)?;
        let result = match self.bounds {
            Bounds::Running => running_value(state)?,
            Bounds::Current => self.state.take().unwrap().value()?,
            Bounds::All => return Ok((None, 0)),
            Bounds::Slice(..) | Bounds::Range(_) => unreachable!(),
        };
        Ok((Some(result), 0))
    }

    pub fn finish(
        &mut self,
        len: usize,
        keys: &[Bson],
        mut emit: impl FnMut(usize, Value, usize) -> Result<()>,
    ) -> Result<()> {
        self.initialize()?;
        let state = self.state.take();
        match self.bounds {
            Bounds::All => {
                if let Some(state) = state {
                    let output = state.value()?;
                    for i in 0..len {
                        check_interrupt()?;
                        // The immutable result is shared by every row. Charge it
                        // to the row that will release the final reference.
                        let bytes = if i + 1 == len { output.memory() } else { 0 };
                        emit(i, output.clone(), bytes)?;
                    }
                }
            }
            Bounds::Slice(..) | Bounds::Range(_) => {
                let inputs = std::mem::take(&mut self.inputs);
                debug_assert_eq!(inputs.len(), len);
                let mut deviation = MovingDeviation::new();
                let mut prefix = State::new(&self.spec, &Value::null(), false)?;
                let mut through = 0;
                let mut previous = (0, 0);
                let range = self.has_range();
                for i in 0..len {
                    check_interrupt()?;
                    let clamp = |offset: i64, inclusive: bool| {
                        (i as i64)
                            .saturating_add(offset)
                            .saturating_add(i64::from(inclusive))
                            .clamp(0, len as i64) as usize
                    };
                    let (start, end, from_start) = match &self.bounds {
                        Bounds::Slice(lo, hi) => (
                            lo.map_or(0, |x| clamp(x, false)),
                            hi.map_or(len, |x| clamp(x, true)),
                            lo.is_none(),
                        ),
                        Bounds::Range(range) => {
                            let (start, end) = range.span(keys, i)?;
                            (start, end, range.prefix())
                        }
                        _ => unreachable!(),
                    };
                    let result = if from_start {
                        // Month-end clamping can move a time edge backwards.
                        if end < through {
                            prefix = State::new(&self.spec, &Value::null(), false)?;
                            through = 0;
                        }
                        add_inputs(&mut prefix, &self.spec, &inputs[through..end])?;
                        through = end;
                        running_value(&mut prefix)?
                    } else if let Some(values) = &mut self.ordered {
                        if start < previous.0 || end < previous.1 {
                            values.clear();
                            previous = (0, 0);
                        }
                        let removed = &inputs[previous.0..start.min(previous.1)];
                        let added = &inputs[start.max(previous.1)..end];
                        previous = (start, end);
                        values.update(removed, added, range)?
                    } else if let Some(sample) = self.deviation {
                        Value::from_bson(deviation.advance(
                            &inputs,
                            start,
                            end,
                            sample,
                            self.has_range(),
                        ))?
                    } else {
                        let mut state = State::new(&self.spec, &Value::null(), false)?;
                        if let State::Selection(values) = &mut state {
                            values.use_window_ties();
                        }
                        add_inputs(&mut state, &self.spec, &inputs[start..end])?;
                        state.value()?
                    };
                    let bytes = result.memory();
                    emit(i, result, bytes)?;
                }
                if let Some(values) = &mut self.ordered {
                    values.clear();
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn add_inputs(state: &mut State, spec: &Spec, inputs: &[Option<Value>]) -> Result<()> {
    for input in inputs {
        check_interrupt()?;
        if !state.needs_input(spec) {
            break;
        }
        state.add(input.clone(), spec)?;
    }
    Ok(())
}

fn running_value(state: &mut State) -> Result<Value> {
    match state {
        State::Quantiles(values) => values.current(),
        State::Sum(sum) => Value::from_bson(sum.value()),
        State::Average {
            sum,
            count,
            classic,
        } => Value::from_bson(sum.average(*count, *classic)),
        State::Deviation { moments, sample } => Value::from_bson(moments.value(*sample)),
        State::Selected(value) => Ok(value.clone().unwrap_or_else(Value::null)),
        State::Bounded(values) => Ok(values.partial()),
        State::Selection(values) => values.clone().value(),
        State::Values { values, .. } => Ok(Value::array(values.clone())),
        _ => unreachable!("unsupported running accumulator"),
    }
}
