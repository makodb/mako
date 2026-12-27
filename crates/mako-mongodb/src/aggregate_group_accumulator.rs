//! Parsed accumulator expressions and mergeable per-group state.
use super::super::sorting::Sorting;
use super::{digest, error};
use crate::{
    arithmetic::{StdDev, Sum},
    error::{Error, Result},
    expression::{compare_values, Context, Expression},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::{cmp::Ordering, collections::HashMap};

#[path = "aggregate_group_n.rs"]
mod bounded;
#[path = "aggregate_accumulator_explain.rs"]
mod explain;
#[path = "aggregate_group_javascript.rs"]
mod javascript;
#[path = "aggregate_group_quantile.rs"]
mod quantile;
#[path = "aggregate_group_ranked.rs"]
mod ranked;
#[path = "aggregate_group_reduce.rs"]
mod reduce;
pub(super) use ranked::MovingRanked;
#[path = "aggregate_group_selection.rs"]
mod selection;

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Kind {
    Sum,
    Average,
    PopulationDeviation,
    SampleDeviation,
    First,
    Last,
    FirstN,
    LastN,
    MinimumN,
    MaximumN,
    Top,
    Bottom,
    TopN,
    BottomN,
    Median,
    Percentile,
    Minimum,
    Maximum,
    Push,
    Set,
    MergeObjects,
    Javascript,
    Reduce,
}

pub(super) struct Spec {
    pub name: bson::FieldName,
    pub expression: Expression,
    pub initializer: Option<Expression>,
    pub sort: Option<Sorting>,
    kind: Kind,
    scripts: Option<std::sync::Arc<javascript::Scripts>>,
    reduce: Option<std::sync::Arc<str>>,
    pub(super) probabilities: Option<Vec<f64>>,
    constant: Option<Bson>,
    pub classic: bool,
}

pub(super) enum State {
    Javascript(Box<javascript::Group>),
    Reduce(Box<reduce::Reducer>),
    Sum(Sum),
    Deviation {
        moments: StdDev,
        sample: bool,
    },
    Average {
        sum: Sum,
        count: u64,
        classic: bool,
    },
    Selected(Option<Value>),
    Bounded(bounded::Values),
    Selection(selection::Selection),
    Ranked(ranked::Ranked),
    Quantiles(Box<quantile::Quantiles>),
    Uninitialized {
        ignore_nullish: bool,
    },
    Values {
        values: Vec<Value>,
        buckets: HashMap<u64, Vec<usize>>,
        bytes: usize,
    },
    Object(crate::object_merge::ObjectMerge),
}

impl Spec {
    pub(super) fn counts_rows(&self) -> bool {
        matches!(self.kind, Kind::Sum) && self.constant == Some(Bson::Int32(1))
    }

    pub(super) fn distinct_last(&self) -> Option<bool> {
        match self.kind {
            Kind::First => Some(false),
            Kind::Last => Some(true),
            _ => None,
        }
    }

    pub fn parse(name: &bson::FieldName, value: &Bson, context: &Context) -> Result<Self> {
        Self::parse_spec(name, value, context, false)
    }

    pub fn window(value: &Bson, context: &Context) -> Result<Self> {
        let mut spec = Self::parse_spec(&"value".into(), value, context, true)?;
        spec.classic = true;
        Ok(spec)
    }

    fn parse_spec(
        name: &bson::FieldName,
        value: &Bson,
        context: &Context,
        window: bool,
    ) -> Result<Self> {
        let object = value
            .as_document()
            .filter(|object| object.keys().next().is_some_and(|key| key.starts_with('$')))
            .ok_or_else(|| {
                Error::from_bytes(
                    40234,
                    "Location40234",
                    [
                        b"The field '".as_slice(),
                        name.as_bytes(),
                        b"' must be an accumulator object",
                    ]
                    .concat(),
                )
            })?;
        if name.contains('.') {
            return Err(Error::from_bytes(
                40235,
                "Location40235",
                [
                    b"The field name '".as_slice(),
                    name.as_bytes(),
                    b"' cannot contain '.'",
                ]
                .concat(),
            ));
        }
        if name.starts_with('$') {
            return Err(error(40236, "group output field must not start with '$'"));
        }
        if object.len() != 1 {
            return Err(error(40238, "group output must have one accumulator"));
        }
        let (operator, operand) = object.iter().next().unwrap();
        let kind = match operator.as_str() {
            Some("$sum") | Some("$count") => Kind::Sum,
            Some("$avg") => Kind::Average,
            Some("$stdDevPop") => Kind::PopulationDeviation,
            Some("$stdDevSamp") => Kind::SampleDeviation,
            Some("$first") => Kind::First,
            Some("$last") => Kind::Last,
            Some("$firstN") => Kind::FirstN,
            Some("$lastN") => Kind::LastN,
            Some("$minN") => Kind::MinimumN,
            Some("$maxN") => Kind::MaximumN,
            Some("$top") => Kind::Top,
            Some("$bottom") => Kind::Bottom,
            Some("$topN") => Kind::TopN,
            Some("$bottomN") => Kind::BottomN,
            Some("$min") => Kind::Minimum,
            Some("$max") => Kind::Maximum,
            Some("$push") => Kind::Push,
            Some("$addToSet") => Kind::Set,
            Some("$mergeObjects") => Kind::MergeObjects,
            Some("$median") => Kind::Median,
            Some("$percentile") => Kind::Percentile,
            Some("$accumulator") if !window => Kind::Javascript,
            Some("$_internalJsReduce") if !window => Kind::Reduce,
            _ => {
                return Err(Error::from_bytes(
                    15952,
                    "Location15952",
                    [
                        b"unknown group operator '".as_slice(),
                        operator.as_bytes(),
                        b"'",
                    ]
                    .concat(),
                ))
            }
        };
        if !window && matches!(operand, Bson::Array(_)) {
            return Err(error(
                40237,
                &format!("The {operator} accumulator is a unary operator"),
            ));
        }
        let mut initializer = None;
        let mut scripts = None;
        let mut reduce = None;
        let mut sort = None;
        let mut probabilities = None;
        let expression = if matches!(kind, Kind::Top | Kind::Bottom | Kind::TopN | Kind::BottomN) {
            let (n, output, pattern) =
                ranked::parse(operand, context, operator.as_str().unwrap(), window)?;
            initializer = Some(n);
            sort = Some(pattern);
            output
        } else if matches!(
            kind,
            Kind::FirstN | Kind::LastN | Kind::MinimumN | Kind::MaximumN
        ) {
            let (n, input) = bounded::parse(operand, context, operator.as_str().unwrap())?;
            initializer = Some(n);
            input
        } else if matches!(kind, Kind::Median | Kind::Percentile) {
            let (input, ps) =
                crate::quantile::parse(operand, context, matches!(kind, Kind::Median), false)?;
            probabilities = Some(ps);
            input
        } else if matches!(kind, Kind::Reduce) {
            let (body, input) = reduce::parse(operand, context)?;
            reduce = Some(body);
            input
        } else if matches!(kind, Kind::Javascript) {
            let (functions, init, args) = javascript::Scripts::parse(operand, context)?;
            scripts = Some(functions);
            initializer = Some(init);
            args
        } else if operator == "$count" {
            if !operand
                .as_document()
                .is_some_and(|object| object.is_empty())
            {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "$count accumulator needs an empty object",
                ));
            }
            Expression::Constant(Value::from_bson(Bson::Int32(1))?)
        } else {
            Expression::parse(operand, context)?
        };
        let constant = match &expression {
            Expression::Constant(value) if matches!(kind, Kind::Sum) => value.scalar().cloned(),
            _ => None,
        };
        Ok(Self {
            name: name.into(),
            expression,
            initializer,
            sort,
            kind,
            scripts,
            reduce,
            probabilities,
            constant,
            classic: false,
        })
    }

    pub fn validate_auto_initializer(&self) -> Result<()> {
        if self.scripts.is_some()
            && self
                .initializer
                .as_ref()
                .is_some_and(|init| !init.is_constant())
        {
            return Err(Error::new(
                2,
                "BadValue",
                "$bucketAuto requires constant $accumulator initArgs",
            ));
        }
        Ok(())
    }

    pub fn requires_classic(&self) -> bool {
        self.reduce.is_some()
            || self.scripts.is_some()
            || self.probabilities.is_some()
            || self
                .sort
                .as_ref()
                .is_some_and(Sorting::requires_classic_group)
    }

    pub fn validate_open(&self) -> Result<()> {
        if !self.classic && self.scripts.is_none() {
            if let Some(initializer) = self
                .initializer
                .as_ref()
                .filter(|value| value.is_constant())
            {
                bounded::initialize(initializer, &Value::object(Vec::new()), false, true)?;
            }
        }
        Ok(())
    }
}

impl State {
    pub fn new(spec: &Spec, key: &Value, named_key: bool) -> Result<Self> {
        Ok(match spec.kind {
            Kind::Reduce => {
                Self::Reduce(Box::new(reduce::Reducer::new(spec.reduce.clone().unwrap())))
            }
            Kind::Javascript => Self::Javascript(Box::new(javascript::Group::new(
                spec.scripts.as_ref().unwrap(),
                spec.initializer.as_ref().unwrap(),
                key,
            )?)),
            Kind::FirstN
            | Kind::LastN
            | Kind::MinimumN
            | Kind::MaximumN
            | Kind::Top
            | Kind::Bottom
            | Kind::TopN
            | Kind::BottomN => {
                let capacity = bounded::initialize(
                    spec.initializer.as_ref().unwrap(),
                    key,
                    spec.classic,
                    named_key,
                )
                .map_err(|failure| {
                    if !matches!(spec.kind, Kind::FirstN) && failure.code == 7695201 {
                        error(
                            7548600,
                            "N accumulator initializer did not produce its state",
                        )
                    } else {
                        failure
                    }
                });
                let capacity = match capacity {
                    Ok(capacity) => capacity,
                    Err(failure) if !spec.classic && failure.code == 7548600 => {
                        // This conversion leaves no newer accumulator state.
                        // Its eventual consumer, after evaluating input/key,
                        // reports the state error. Min/max can first skip nulls.
                        return Ok(Self::Uninitialized {
                            ignore_nullish: matches!(spec.kind, Kind::MinimumN | Kind::MaximumN),
                        });
                    }
                    Err(failure) => return Err(failure),
                };
                if let Some(sort) = &spec.sort {
                    Self::Ranked(ranked::Ranked::new(
                        capacity,
                        sort,
                        matches!(spec.kind, Kind::Bottom | Kind::BottomN),
                        matches!(spec.kind, Kind::Top | Kind::Bottom),
                        spec.classic,
                    ))
                } else if matches!(spec.kind, Kind::MinimumN | Kind::MaximumN) {
                    Self::Selection(selection::Selection::new(
                        capacity,
                        matches!(spec.kind, Kind::MaximumN),
                        spec.classic,
                    ))
                } else {
                    Self::Bounded(bounded::Values::new(
                        capacity,
                        matches!(spec.kind, Kind::LastN),
                    ))
                }
            }
            Kind::Median | Kind::Percentile => Self::Quantiles(Box::new(quantile::Quantiles::new(
                spec.probabilities.as_ref().unwrap(),
                matches!(spec.kind, Kind::Median),
            ))),
            Kind::Sum => Self::Sum(Sum::new(if spec.classic {
                spec.constant.as_ref()
            } else {
                None
            })),
            Kind::Average => Self::Average {
                sum: Sum::new(None),
                count: 0,
                classic: spec.classic,
            },
            Kind::PopulationDeviation | Kind::SampleDeviation => Self::Deviation {
                moments: StdDev::new(spec.classic),
                sample: matches!(spec.kind, Kind::SampleDeviation),
            },
            Kind::Push | Kind::Set => Self::Values {
                values: Vec::new(),
                buckets: HashMap::new(),
                bytes: 0,
            },
            Kind::MergeObjects => Self::Object(crate::object_merge::ObjectMerge::default()),
            _ => Self::Selected(None),
        })
    }

    pub fn needs_input(&self, spec: &Spec) -> bool {
        match (self, spec.kind) {
            (Self::Selected(Some(_)), Kind::First) => false,
            (Self::Bounded(values), Kind::FirstN) if !spec.classic => !values.is_full(),
            _ => true,
        }
    }

    pub fn memory(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(match self {
            Self::Selected(value) => value.as_ref().map_or(0, Value::memory),
            Self::Bounded(values) => values.memory(),
            Self::Selection(values) => values.memory(),
            Self::Ranked(values) => values.memory(),
            Self::Quantiles(values) => values.memory(),
            Self::Javascript(group) => group.memory(),
            Self::Reduce(reducer) => reducer.memory(),
            Self::Values { bytes, .. } => *bytes,
            Self::Object(object) => object.memory(),
            _ => 0,
        })
    }

    pub fn add_row(&mut self, row: &Value, spec: &Spec) -> Result<()> {
        let value = spec.expression.evaluate(row, None).map_err(|failure| {
            if spec.initializer.is_some() && !spec.classic && failure.code == 40066 {
                failure.with_code(7158303, "Location7158303")
            } else {
                failure
            }
        })?;
        if let Some(sort) = &spec.sort {
            let key = sort.ranked_key(row, spec.classic)?;
            if let Self::Ranked(values) = self {
                return values.add(key, value);
            }
        }
        self.add(value, spec)
    }

    pub fn add(&mut self, value: Option<Value>, spec: &Spec) -> Result<()> {
        match self {
            Self::Uninitialized { ignore_nullish } => {
                if !*ignore_nullish || value.as_ref().is_some_and(|value| !value.is_nullish()) {
                    return Err(error(
                        7548600,
                        "N accumulator initializer did not produce its state",
                    ));
                }
            }
            Self::Quantiles(values) => values.add(value.as_ref())?,
            Self::Javascript(group) => group.add(value)?,
            Self::Reduce(reducer) => reducer.add(value.as_ref())?,
            Self::Bounded(values) => values.add(value)?,
            Self::Selection(values) => values.add(value)?,
            Self::Ranked(_) => unreachable!("ranked input needs a sort key"),
            Self::Deviation { moments, .. } => {
                if let Some(scalar) = value.as_ref().and_then(Value::scalar) {
                    moments.add(scalar)?;
                }
            }
            Self::Sum(sum) => {
                if let Some(scalar) = value.as_ref().and_then(Value::scalar) {
                    sum.add(scalar);
                }
            }
            Self::Average { sum, count, .. } => {
                if value
                    .as_ref()
                    .and_then(Value::scalar)
                    .is_some_and(|value| sum.add(value))
                {
                    *count = count.checked_add(1).ok_or_else(|| {
                        Error::new(15, "Overflow", "average input count overflow")
                    })?;
                }
            }
            Self::Selected(previous) => {
                let next = match spec.kind {
                    Kind::First => previous.is_none(),
                    Kind::Last => true,
                    Kind::Minimum | Kind::Maximum => {
                        let Some(value) = &value else { return Ok(()) };
                        if value.is_nullish() {
                            return Ok(());
                        }
                        match previous {
                            None => true,
                            Some(previous) => {
                                let order = compare_values(previous, value)?;
                                (!spec.classic && order == Ordering::Equal)
                                    || order
                                        == if matches!(spec.kind, Kind::Minimum) {
                                            Ordering::Greater
                                        } else {
                                            Ordering::Less
                                        }
                            }
                        }
                    }
                    _ => unreachable!(),
                };
                if next {
                    *previous = Some(value.unwrap_or_else(Value::null));
                }
            }
            Self::Values {
                values,
                buckets,
                bytes,
            } => {
                let Some(value) = value else { return Ok(()) };
                if matches!(spec.kind, Kind::Set) {
                    let hash = digest(&value)?;
                    let bucket = buckets.entry(hash).or_default();
                    for index in bucket.iter() {
                        if compare_values(&values[*index], &value)? == Ordering::Equal {
                            return Ok(());
                        }
                    }
                    bucket.push(values.len());
                }
                *bytes = bytes.saturating_add(value.memory());
                values.push(value);
                if *bytes > MEMORY_LIMIT {
                    return Err(Error::new(
                        146,
                        "ExceededMemoryLimit",
                        "array accumulator exceeded its memory limit",
                    ));
                }
            }
            Self::Object(object) => object.add(value.as_ref(), spec.classic)?,
        }
        Ok(())
    }

    pub fn value(self) -> Result<Value> {
        match self {
            Self::Uninitialized { .. } => Err(error(
                7548600,
                "N accumulator initializer did not produce its state",
            )),
            Self::Deviation { moments, sample } => Value::from_bson(moments.value(sample)),
            Self::Sum(sum) => Value::from_bson(sum.value()),
            Self::Average {
                sum,
                count,
                classic,
            } => Value::from_bson(sum.average(count, classic)),
            Self::Selected(value) => Ok(value.unwrap_or_else(Value::null)),
            Self::Bounded(values) => Ok(values.value()),
            Self::Selection(values) => values.value(),
            Self::Ranked(values) => values.value(),
            Self::Quantiles(values) => values.value(),
            Self::Javascript(group) => group.value(),
            Self::Reduce(reducer) => reducer.value(),
            Self::Values { values, .. } => Ok(Value::array(values)),
            Self::Object(object) => Ok(object.value()),
        }
    }

    pub fn partial(&self) -> Result<Value> {
        match self {
            Self::Uninitialized { .. } => Ok(Value::null()),
            Self::Deviation { moments, .. } => Value::from_bson(moments.partial()),
            Self::Sum(sum) => Value::from_bson(sum.partial()),
            Self::Average { sum, count, .. } => Ok(Value::array(vec![
                Value::from_bson(sum.partial())?,
                Value::from_bson(Bson::Int64(*count as i64))?,
            ])),
            Self::Selected(value) => Ok(Value::array(value.iter().cloned().collect())),
            Self::Bounded(values) => Ok(values.partial()),
            Self::Selection(values) => Ok(values.partial()),
            Self::Ranked(values) => Ok(values.partial()),
            Self::Quantiles(values) => values.partial(),
            Self::Javascript(group) => group.partial(),
            Self::Reduce(reducer) => reducer.partial(),
            Self::Values { values, .. } => Ok(Value::array(values.clone())),
            Self::Object(object) => Ok(object.partial()),
        }
    }

    pub fn merge(&mut self, partial: &Value, spec: &Spec) -> Result<()> {
        match self {
            Self::Uninitialized { .. } => (),
            Self::Ranked(values) => values.merge(partial)?,
            Self::Quantiles(values) => values.merge(partial)?,
            Self::Javascript(group) => group.merge(partial)?,
            Self::Reduce(reducer) => reducer.add((!partial.is_nullish()).then_some(partial))?,
            Self::Deviation { moments, .. } => moments.merge(&partial.materialize(1024)?)?,
            Self::Sum(sum) => sum.merge(&partial.materialize(1024)?),
            Self::Average { sum, count, .. } => {
                let Data::Array(parts) = partial.data() else {
                    unreachable!("private average state")
                };
                sum.merge(&parts[0].materialize(1024)?);
                *count = count
                    .checked_add(parts[1].scalar().unwrap().as_i64().unwrap() as u64)
                    .ok_or_else(|| Error::new(15, "Overflow", "average input count overflow"))?;
            }
            Self::Selected(_) | Self::Values { .. } | Self::Bounded(_) | Self::Selection(_) => {
                let Data::Array(parts) = partial.data() else {
                    unreachable!("private accumulator state")
                };
                for part in parts {
                    self.add(Some(part.clone()), spec)?;
                }
            }
            Self::Object(_) => self.add(Some(partial.clone()), spec)?,
        }
        Ok(())
    }
}
