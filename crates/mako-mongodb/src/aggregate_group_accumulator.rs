//! Parsed accumulator expressions and mergeable per-group state.
use super::{digest, error};
use crate::{
    arithmetic::{StdDev, Sum},
    error::{Error, Result},
    expression::{compare_values, Context, Expression},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::{cmp::Ordering, collections::HashMap};

const MEMORY_LIMIT: usize = 100 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Kind {
    Sum,
    Average,
    PopulationDeviation,
    SampleDeviation,
    First,
    Last,
    Minimum,
    Maximum,
    Push,
    Set,
    MergeObjects,
}

pub(super) struct Spec {
    pub name: String,
    pub expression: Expression,
    kind: Kind,
    constant: Option<Bson>,
    pub classic: bool,
}

pub(super) enum State {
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
    Values {
        values: Vec<Value>,
        buckets: HashMap<u64, Vec<usize>>,
        bytes: usize,
    },
    Object {
        fields: Vec<(String, Value)>,
        index: HashMap<String, usize>,
        bytes: usize,
    },
}

impl Spec {
    pub fn parse(name: &str, value: &Bson, context: &Context) -> Result<Self> {
        let object = value
            .as_document()
            .filter(|object| object.keys().next().is_some_and(|key| key.starts_with('$')))
            .ok_or_else(|| error(40234, "group output must be an accumulator object"))?;
        if name.contains('.') {
            return Err(error(40235, "group output field must not contain '.'"));
        }
        if name.starts_with('$') {
            return Err(error(40236, "group output field must not start with '$'"));
        }
        if object.len() != 1 {
            return Err(error(40238, "group output must have one accumulator"));
        }
        let (operator, operand) = object.iter().next().unwrap();
        let kind = match operator.as_str() {
            "$sum" | "$count" => Kind::Sum,
            "$avg" => Kind::Average,
            "$stdDevPop" => Kind::PopulationDeviation,
            "$stdDevSamp" => Kind::SampleDeviation,
            "$first" => Kind::First,
            "$last" => Kind::Last,
            "$min" => Kind::Minimum,
            "$max" => Kind::Maximum,
            "$push" => Kind::Push,
            "$addToSet" => Kind::Set,
            "$mergeObjects" => Kind::MergeObjects,
            "$accumulator" | "$bottom" | "$bottomN" | "$firstN" | "$lastN" | "$maxN" | "$minN"
            | "$median" | "$percentile" | "$top" | "$topN" => {
                return Err(Error::unsupported(format!(
                    "group accumulator {operator} is not implemented"
                )));
            }
            _ => return Err(error(15952, "unknown group accumulator")),
        };
        if matches!(operand, Bson::Array(_)) {
            return Err(error(40237, "group accumulator is unary"));
        }
        let expression = if operator == "$count" {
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
            kind,
            constant,
            classic: false,
        })
    }
}

impl State {
    pub fn new(spec: &Spec) -> Self {
        match spec.kind {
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
            Kind::MergeObjects => Self::Object {
                fields: Vec::new(),
                index: HashMap::new(),
                bytes: 0,
            },
            _ => Self::Selected(None),
        }
    }

    pub fn needs_input(&self, spec: &Spec) -> bool {
        !matches!((self, spec.kind), (Self::Selected(Some(_)), Kind::First))
    }

    pub fn memory(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(match self {
            Self::Selected(value) => value.as_ref().map_or(0, Value::memory),
            Self::Values { bytes, .. } | Self::Object { bytes, .. } => *bytes,
            _ => 0,
        })
    }

    pub fn add(&mut self, value: Option<Value>, spec: &Spec) -> Result<()> {
        match self {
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
            Self::Object {
                fields,
                index,
                bytes,
            } => {
                let Some(value) = value.filter(|value| !value.is_nullish()) else {
                    return Ok(());
                };
                let Data::Object { fields: input, .. } = value.data() else {
                    return Err(error(
                        if spec.classic { 40400 } else { 5911200 },
                        "$mergeObjects requires object inputs",
                    ));
                };
                for (name, value) in input {
                    if let Some(position) = index.get(name) {
                        *bytes = bytes
                            .saturating_sub(fields[*position].1.memory())
                            .saturating_add(value.memory());
                        fields[*position].1 = value.clone();
                    } else {
                        index.insert(name.clone(), fields.len());
                        *bytes = bytes
                            .saturating_add(name.len())
                            .saturating_add(value.memory());
                        fields.push((name.clone(), value.clone()));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn value(self) -> Result<Value> {
        match self {
            Self::Deviation { moments, sample } => Value::from_bson(moments.value(sample)),
            Self::Sum(sum) => Value::from_bson(sum.value()),
            Self::Average {
                sum,
                count,
                classic,
            } => Value::from_bson(sum.average(count, classic)),
            Self::Selected(value) => Ok(value.unwrap_or_else(Value::null)),
            Self::Values { values, .. } => Ok(Value::array(values)),
            Self::Object { fields, .. } => Ok(Value::object(fields)),
        }
    }

    pub fn partial(&self) -> Result<Value> {
        match self {
            Self::Deviation { moments, .. } => Value::from_bson(moments.partial()),
            Self::Sum(sum) => Value::from_bson(sum.partial()),
            Self::Average { sum, count, .. } => Ok(Value::array(vec![
                Value::from_bson(sum.partial())?,
                Value::from_bson(Bson::Int64(*count as i64))?,
            ])),
            Self::Selected(value) => Ok(Value::array(value.iter().cloned().collect())),
            Self::Values { values, .. } => Ok(Value::array(values.clone())),
            Self::Object { fields, .. } => Ok(Value::object(fields.clone())),
        }
    }

    pub fn merge(&mut self, partial: &Value, spec: &Spec) -> Result<()> {
        match self {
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
            Self::Selected(_) | Self::Values { .. } => {
                let Data::Array(parts) = partial.data() else {
                    unreachable!("private accumulator state")
                };
                for part in parts {
                    self.add(Some(part.clone()), spec)?;
                }
            }
            Self::Object { .. } => self.add(Some(partial.clone()), spec)?,
        }
        Ok(())
    }
}
