//! Document and range frames share $group's BSON arithmetic and selection rules.
//! Running totals and whole partitions use one accumulator. Other frames
//! retain evaluated inputs so an expression only runs once per document.
use super::accumulator::{MovingRanked, Spec, State};
use crate::{
    error::{Error, Result},
    expression::{Context, Expression},
    expression_value::Value,
    session_cache::check_interrupt,
};
use bson::{Bson, Document, FieldName};

#[path = "aggregate_window_calculus.rs"]
mod calculus;
#[path = "aggregate_window_covariance.rs"]
mod covariance;
#[path = "aggregate_window_deviation.rs"]
mod deviation;

#[path = "aggregate_window_sliding.rs"]
mod sliding;
use sliding::Sliding;

#[path = "aggregate_window_range.rs"]
mod range;

#[path = "aggregate_window_ordered.rs"]
mod ordered;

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
    fn moving(&self) -> bool {
        match self {
            Self::Current | Self::Slice(Some(_), _) => true,
            Self::Range(range) => !range.prefix(),
            _ => false,
        }
    }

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

fn numeric(value: &Value) -> Option<&Bson> {
    match value.scalar()? {
        n @ (Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)) => Some(n),
        _ => None,
    }
}

enum Method {
    Calculus(Box<calculus::Calculus>),
    Group(Box<Group>),
    Sliding {
        input: Box<Expression>,
        values: Box<Sliding>,
    },
}

struct Group {
    spec: Spec,
    state: Option<State>,
    ranked: Option<MovingRanked>,
}

impl Method {
    fn parse(key: &FieldName, operand: &Bson, bounds: &Bounds, context: &Context) -> Result<Self> {
        if matches!(key.as_str(), Some("$covariancePop" | "$covarianceSamp")) {
            return Ok(Self::Sliding {
                input: Box::new(Expression::parse(operand, context)?),
                values: Box::new(Sliding::covariance(key == "$covarianceSamp")),
            });
        }
        let mut operation = Document::new();
        operation.insert(key.clone(), operand.clone());
        let spec = Spec::window(&Bson::Document(operation), context)?;
        if bounds.moving() {
            if let Some(values) =
                Sliding::moving(key.as_str().unwrap(), spec.probabilities.as_deref())
            {
                return Ok(Self::Sliding {
                    input: Box::new(spec.expression),
                    values: Box::new(values),
                });
            }
        }
        Ok(Self::Group(Box::new(Group {
            spec,
            state: None,
            ranked: None,
        })))
    }

    fn expression(&mut self) -> &mut Expression {
        match self {
            Self::Calculus(values) => values.expression(),
            Self::Group(group) => &mut group.spec.expression,
            Self::Sliding { input, .. } => input,
        }
    }

    fn entry_size(&self) -> usize {
        match self {
            Self::Calculus(values) => values.entry_size(),
            Self::Group(_) => 0,
            Self::Sliding { values, .. } => values.entry_size(),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Calculus(values) => values.clear(),
            Self::Group(group) => {
                group.state = None;
                if let Some(ranked) = &mut group.ranked {
                    ranked.clear();
                }
            }
            Self::Sliding { values, .. } => values.clear(),
        }
    }

    fn push(&mut self, row: &Value, bounds: &Bounds) -> Result<Option<Value>> {
        match self {
            Self::Calculus(values) => values.push(row, bounds),
            Self::Sliding { input, values } => {
                let value = input.evaluate(row, None)?;
                if matches!(bounds, Bounds::Current) {
                    return values.current(value.as_ref()).map(Some);
                }
                if let Some(value) = value {
                    values.change(&value, true)?;
                }
                if matches!(bounds, Bounds::All) {
                    return Ok(None);
                }
                values.value().map(Some)
            }
            Self::Group(group) => {
                if group.state.is_none() {
                    group.state = Some(State::new(&group.spec, &Value::null(), false)?);
                }
                let state = group.state.as_mut().unwrap();
                state.add_row(row, &group.spec)?;
                Ok(Some(match bounds {
                    Bounds::Running => running_value(state)?,
                    Bounds::Current => group.state.take().unwrap().value()?,
                    Bounds::All => return Ok(None),
                    _ => unreachable!(),
                }))
            }
        }
    }

    fn whole(&mut self) -> Result<Value> {
        match self {
            Self::Calculus(values) => values.whole(),
            Self::Group(group) => group.state.take().unwrap().value(),
            Self::Sliding { values, .. } => values.value(),
        }
    }

    fn span(
        &mut self,
        inputs: &[Option<Value>],
        (start, end): (usize, usize),
        previous: &mut (usize, usize),
        from_start: bool,
    ) -> Result<Value> {
        // Month-end clamping can move a time edge backwards.
        if start < previous.0 || end < previous.1 {
            self.clear();
            *previous = (0, 0);
        }
        let result = match self {
            Self::Calculus(values) => values.span(inputs, (start, end), *previous, from_start)?,
            Self::Sliding { values, .. } => {
                let removed = &inputs[previous.0..start.min(previous.1)];
                let added = &inputs[start.max(previous.1)..end];
                values.update(removed, added)?
            }
            Self::Group(group) if from_start => {
                if group.state.is_none() {
                    group.state = Some(State::new(&group.spec, &Value::null(), false)?);
                }
                let state = group.state.as_mut().unwrap();
                add_inputs(state, &group.spec, &inputs[previous.1..end])?;
                running_value(state)?
            }
            Self::Group(group) => {
                if let Some(ranked) = &mut group.ranked {
                    let value = ranked.advance(&group.spec, inputs, start, end, previous.1)?;
                    *previous = (start, end);
                    return Ok(value);
                }
                let mut state = State::new(&group.spec, &Value::null(), false)?;
                if let State::Selection(values) = &mut state {
                    values.use_window_ties();
                }
                add_inputs(&mut state, &group.spec, &inputs[start..end])?;
                state.value()?
            }
        };
        *previous = (start, end);
        Ok(result)
    }
}

pub(in crate::aggregate) struct Frame {
    initialized: bool,
    method: Method,
    bounds: Bounds,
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
            if matches!(
                key.as_str(),
                Some(
                    "$median"
                        | "$percentile"
                        | "$integral"
                        | "$derivative"
                        | "$top"
                        | "$bottom"
                        | "$topN"
                        | "$bottomN"
                )
            ) {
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
        let (method, bounds) = match key.as_str() {
            Some(name @ ("$integral" | "$derivative")) => {
                let (values, bounds) =
                    calculus::Calculus::parse(name, operand, spec, sort, context)?;
                (Method::Calculus(Box::new(values)), bounds)
            }
            _ => {
                let bounds = Bounds::parse(spec, sort, context)?;
                (Method::parse(key, operand, &bounds, context)?, bounds)
            }
        };
        Ok(Self {
            initialized: false,
            method,
            bounds,
            inputs: Vec::new(),
        })
    }

    pub fn expression(&mut self) -> &mut Expression {
        self.method.expression()
    }

    // The window executor evaluates n against an empty document, once, even
    // on empty input. Defer errors until execution (including getMore).
    fn initialize(&mut self) -> Result<()> {
        if self.initialized {
            return Ok(());
        }
        let Method::Group(group) = &mut self.method else {
            self.initialized = true;
            return Ok(());
        };
        if let Some(expr) = &mut group.spec.initializer {
            let value = expr.evaluate(&Value::object(Vec::new()), None)?;
            let n = crate::n_accumulator::validate(value.as_ref(), true, false)?;
            *expr = Expression::Constant(Value::from_bson(Bson::Int64(n as i64))?);
            if group.spec.sort.is_some()
                && self.bounds.moving()
                && !matches!(self.bounds, Bounds::Current)
            {
                group.ranked = Some(MovingRanked::new(&group.spec, n));
            }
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
        if matches!(self.bounds, Bounds::Slice(..) | Bounds::Range(_)) {
            // A derivative evaluates only the endpoints. Integration visits
            // only observations actually admitted to a frame.
            let input = match &self.method {
                Method::Calculus(_) => Some(row.clone()),
                Method::Group(group) if group.spec.sort.is_some() => Some(row.clone()),
                _ => self.expression().evaluate(row, None)?,
            };
            let bytes = std::mem::size_of::<Option<Value>>()
                .saturating_add(self.method.entry_size())
                .saturating_add(input.as_ref().map_or(0, Value::memory));
            self.inputs.push(input);
            return Ok((None, bytes));
        }
        Ok((self.method.push(row, &self.bounds)?, 0))
    }

    pub fn finish(
        &mut self,
        len: usize,
        keys: &[Bson],
        mut emit: impl FnMut(usize, Value, usize) -> Result<()>,
    ) -> Result<Option<(usize, Error)>> {
        self.initialize()?;
        match self.bounds {
            Bounds::All => {
                if len > 0 {
                    let output = self.method.whole()?;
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
                let mut previous = (0, 0);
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
                    let result =
                        match self
                            .method
                            .span(&inputs, (start, end), &mut previous, from_start)
                        {
                            Ok(result) => result,
                            Err(error) => return Ok(Some((i, error))),
                        };
                    let bytes = result.memory();
                    emit(i, result, bytes)?;
                }
            }
            _ => {}
        }
        self.method.clear();
        Ok(None)
    }
}

fn add_inputs(state: &mut State, spec: &Spec, inputs: &[Option<Value>]) -> Result<()> {
    for input in inputs {
        check_interrupt()?;
        if !state.needs_input(spec) {
            break;
        }
        if spec.sort.is_some() {
            state.add_row(input.as_ref().expect("ranked window input is a row"), spec)?;
        } else {
            state.add(input.clone(), spec)?;
        }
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
        State::Ranked(values) => values.clone().value(),
        State::Values { values, .. } => Ok(Value::array(values.clone())),
        _ => unreachable!("unsupported running accumulator"),
    }
}
