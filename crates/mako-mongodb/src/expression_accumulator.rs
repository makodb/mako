//! Accumulator expressions reduce values within one document.
use super::Scope;
use super::{compare_values, Context, Expression};
use crate::{
    arithmetic::{StdDev, Sum},
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::Bson;
use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operator {
    Sum,
    Average,
    Minimum,
    Maximum,
    PopulationDeviation,
    SampleDeviation,
    MergeObjects,
}

#[derive(Clone)]
pub(crate) struct Function {
    operator: Operator,
    pub operands: Vec<Expression>,
}

impl Function {
    pub(super) fn name(&self) -> &'static str {
        match self.operator {
            Operator::Sum => "$sum",
            Operator::Average => "$avg",
            Operator::Minimum => "$min",
            Operator::Maximum => "$max",
            Operator::PopulationDeviation => "$stdDevPop",
            Operator::SampleDeviation => "$stdDevSamp",
            Operator::MergeObjects => "$mergeObjects",
        }
    }

    pub fn parse(operator: &str, operand: &Bson, context: &Context) -> Result<Self> {
        let operator = match operator {
            "$sum" => Operator::Sum,
            "$avg" => Operator::Average,
            "$min" => Operator::Minimum,
            "$max" => Operator::Maximum,
            "$stdDevPop" => Operator::PopulationDeviation,
            "$stdDevSamp" => Operator::SampleDeviation,
            "$mergeObjects" => Operator::MergeObjects,
            _ => unreachable!("registered accumulator expression"),
        };
        let operands = match operand {
            Bson::Array(values) => values.as_slice(),
            value => std::slice::from_ref(value),
        }
        .iter()
        .map(|value| Expression::parse(value, context))
        .collect::<Result<_>>()?;
        Ok(Self { operator, operands })
    }

    pub fn is_constant(&self) -> bool {
        self.operands.iter().all(Expression::is_constant)
    }

    fn associative(&self) -> bool {
        self.operands.len() != 1
            && matches!(
                self.operator,
                Operator::Sum | Operator::Minimum | Operator::Maximum
            )
    }

    pub fn optimize(mut self, classic: &mut bool) -> Result<Self> {
        self.operands = self
            .operands
            .into_iter()
            .map(|operand| operand.optimize_tracking(classic))
            .collect::<Result<_>>()?;
        // Fully constant expressions retain their own reduction boundaries.
        // Single operands may expand an array, so they cannot be flattened.
        if self.is_constant() || !self.associative() {
            return Ok(self);
        }
        let mut pending = std::mem::take(&mut self.operands);
        pending.reverse();
        let mut constants = Vec::new();
        while let Some(operand) = pending.pop() {
            match operand {
                Expression::Constant(_) | Expression::Remove => constants.push(operand),
                Expression::Accumulator(function)
                    if function.operator == self.operator && function.associative() =>
                {
                    pending.extend(function.operands.into_iter().rev());
                }
                operand => self.operands.push(operand),
            }
        }
        // These three operators fold constants together after the variable
        // operands. Retaining this order matters for rounding and equal BSON.
        if constants.len() > 1 {
            let folded = Self {
                operator: self.operator,
                operands: constants,
            }
            .evaluate(&Scope::new(&Value::object(Vec::new())))?;
            self.operands.push(Expression::Constant(folded));
        } else {
            self.operands.extend(constants);
        }
        Ok(self)
    }

    pub fn evaluate(&self, root: &Scope<'_>) -> Result<Value> {
        let mut sum = Sum::new(None);
        let mut count = 0u64;
        let mut deviation = StdDev::new(true);
        let mut selected: Option<Value> = None;
        let mut object = crate::object_merge::ObjectMerge::default();
        let mut add = |value: Option<&Value>| -> Result<()> {
            match self.operator {
                Operator::MergeObjects => object.add(value, true)?,
                Operator::Sum | Operator::Average => {
                    if value
                        .and_then(Value::scalar)
                        .is_some_and(|value| sum.add(value))
                    {
                        count = count.checked_add(1).ok_or_else(|| {
                            Error::new(15, "Overflow", "expression numeric input count overflow")
                        })?;
                    }
                }
                Operator::PopulationDeviation | Operator::SampleDeviation => {
                    if let Some(value) = value.and_then(Value::scalar) {
                        deviation.add(value)?;
                    }
                }
                Operator::Minimum | Operator::Maximum => {
                    let Some(value) = value.filter(|value| !value.is_nullish()) else {
                        return Ok(());
                    };
                    let replace = match &selected {
                        None => true,
                        Some(previous) => {
                            compare_values(previous, value)?
                                == if self.operator == Operator::Minimum {
                                    Ordering::Greater
                                } else {
                                    Ordering::Less
                                }
                        }
                    };
                    if replace {
                        selected = Some(value.clone());
                    }
                }
            }
            Ok(())
        };
        if let [operand] = self.operands.as_slice() {
            let value = operand.eval(root, None)?;
            if let Some(Data::Array(values)) = value.as_ref().map(Value::data) {
                for value in values {
                    add(Some(value))?;
                }
            } else {
                add(value.as_ref())?;
            }
        } else {
            for operand in &self.operands {
                add(operand.eval(root, None)?.as_ref())?;
            }
        }
        match self.operator {
            Operator::MergeObjects => Ok(object.value()),
            Operator::Sum => Value::from_bson(sum.value()),
            Operator::Average => Value::from_bson(sum.average(count, true)),
            Operator::PopulationDeviation | Operator::SampleDeviation => {
                Value::from_bson(deviation.value(self.operator == Operator::SampleDeviation))
            }
            Operator::Minimum | Operator::Maximum => Ok(selected.unwrap_or_else(Value::null)),
        }
    }
}
